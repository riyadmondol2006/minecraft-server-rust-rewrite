//! Regression tests for docs/reviews/storage-review.md. They use only the public API that
//! existed when the review was written, so they also demonstrate the failures on that code.
//! Evidence files from the reviewer's worlds (gitignored `run/review-storage/`) are used when
//! present; the synthetic parts always run.
use mc_anvil::*;
use mc_nbt::{Compound, List, Tag};
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    let mut p = Path::new(env!("CARGO_MANIFEST_DIR")).canonicalize().unwrap();
    while !p.join("AGENTS.md").is_file() {
        if !p.pop() {
            panic!("repository root not found");
        }
    }
    p
}
fn evidence(rel: &str) -> Option<PathBuf> {
    let p = repo_root().join("run/review-storage/worlds").join(rel);
    if p.exists() {
        Some(p)
    } else {
        eprintln!("skipping evidence part: {} not present", p.display());
        None
    }
}
fn tmp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("mcrs-review-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}
const UUID: &str = "f3cb0527-6887-3812-8a10-13ebfbcccad0";

/// C1: 26.3 stores players in `players/data/` (vanilla `LevelResource.PLAYER_DATA_DIR`).
#[test]
fn c1_player_data_lives_in_players_data() {
    if let Some(world) = evidence("large-resave") {
        // the official server wrote this file when a client joined
        let p = PlayerData::read(&world, UUID).expect("read the file vanilla 26.3 wrote");
        assert!(p.position().is_some());
    }
    let w = tmp("c1");
    let mut raw = Compound::new();
    raw.insert("DataVersion".into(), Tag::Int(DATA_VERSION));
    raw.insert("Pos".into(), Tag::List(List::Double(vec![1.0, 2.0, 3.0])));
    PlayerData { raw }.write(&w, UUID, true).unwrap();
    assert!(w.join("players/data").join(format!("{UUID}.dat")).is_file());
    assert!(!w.join("playerdata").exists());
    std::fs::remove_dir_all(w).unwrap();
}

/// C2: a temp file left by a crash must not make later saves fail.
#[test]
fn c2_stale_temp_files_do_not_block_saves() {
    let dir = tmp("c2");
    let mut data = Compound::new();
    data.insert("DataVersion".into(), Tag::Int(DATA_VERSION));
    let mut root = Compound::new();
    root.insert("Data".into(), Tag::Compound(data));
    let level = LevelData { root };
    level.write(&dir, true).unwrap();
    std::fs::write(dir.join("level.dat.mcrs-tmp"), b"partial").unwrap();
    for _ in 0..3 {
        level.write(&dir, true).expect("level.dat save after a stale temp file");
    }
    let mut r = RegionFile::open(dir.join("region/r.0.0.mca"), false).unwrap();
    let big: Vec<u8> = (0..1_200_000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
    r.write(1, 1, &big, Compression::None).unwrap();
    std::fs::write(dir.join("region/c.1.1.mcc.mcrs-tmp"), b"partial").unwrap();
    let mut big2 = big.clone();
    big2[0] ^= 1;
    r.write(1, 1, &big2, Compression::None).expect("external chunk save after a stale temp file");
    assert_eq!(r.read(1, 1).unwrap().unwrap(), big2);
    std::fs::remove_dir_all(dir).unwrap();
}

/// What vanilla `RegionFile` can read after truncation (the reviewer's model: an entry is
/// dropped iff start*4096 > size; a record is readable iff all of its stream is present).
fn vanilla_readable(bytes: &[u8], len: usize) -> usize {
    let mut ok = 0;
    for i in 0..1024 {
        let loc = u32::from_be_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap());
        if loc == 0 {
            continue;
        }
        let start = (loc >> 8) as usize * 4096;
        if start + 5 > len {
            continue;
        }
        let n = u32::from_be_bytes(bytes[start..start + 4].try_into().unwrap()) as usize;
        if start + 4 + n <= len {
            ok += 1;
        }
    }
    ok
}
fn mcrs_readable(p: &Path) -> usize {
    let Ok(mut r) = RegionFile::open_read_only(p) else { return 0 };
    let mut ok = 0;
    for s in r.occupied_slots() {
        if matches!(r.read_nbt((s % 32) as i32, (s / 32) as i32), Ok(Some(_))) {
            ok += 1;
        }
    }
    ok
}

/// M1: truncation or a short file only loses the affected records, like vanilla.
#[test]
fn m1_truncated_regions_match_vanilla() {
    let dir = tmp("m1");
    let p = dir.join("r.0.0.mca");
    let src = evidence("normal-a/dimensions/minecraft/overworld/region/r.0.0.mca");
    let bytes = match &src {
        Some(s) => std::fs::read(s).unwrap(),
        None => {
            let mut r = RegionFile::open(&p, false).unwrap();
            for i in 0..200 {
                let mut c = Compound::new();
                c.insert("DataVersion".into(), Tag::Int(DATA_VERSION));
                c.insert("pad".into(), Tag::ByteArray(vec![i as i8; 3000 + i * 50]));
                r.write_nbt(i as i32 % 32, i as i32 / 32, &c, Compression::Zlib).unwrap();
            }
            drop(r);
            std::fs::read(&p).unwrap()
        }
    };
    let sectors = bytes.len() / 4096;
    for cut in [1usize, 2, 8, 64, sectors / 2] {
        let len = sectors.saturating_sub(cut) * 4096 + if cut == 1 { 100 } else { 0 };
        std::fs::write(&p, &bytes[..len.min(bytes.len())]).unwrap();
        let want = vanilla_readable(&bytes, len);
        assert_eq!(mcrs_readable(&p), want, "truncated by {cut} sectors");
        assert!(RegionFile::open(&p, false).is_ok(), "writable after truncation by {cut}");
    }
    for len in [0usize, 4096, 8191] {
        std::fs::write(&p, &bytes[..len]).unwrap();
        let mut r = RegionFile::open(&p, false).expect("short region opens");
        r.write(2, 2, b"\x0a\x00\x00\x00", Compression::Zlib).expect("short region is writable");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// M4: region-local coordinates on another region must not alias r.0.0's external chunk.
#[test]
fn m4_external_chunks_do_not_collide() {
    let dir = tmp("m4");
    let big = |t: u8| -> Vec<u8> { (0..1_100_000u32).map(|i| ((i.wrapping_mul(2654435761) >> 11) as u8) ^ t).collect() };
    let mut a = RegionFile::open(dir.join("r.0.0.mca"), false).unwrap();
    let mut b = RegionFile::open(dir.join("r.1.0.mca"), false).unwrap();
    a.write(3, 3, &big(1), Compression::None).unwrap();
    let _ = b.write(3, 3, &big(2), Compression::None); // misuse: local coordinates
    assert_eq!(a.read(3, 3).unwrap().unwrap(), big(1), "r.0.0's external chunk intact");
    std::fs::remove_dir_all(dir).unwrap();
}

/// m3: a section without `biomes` is plains (not registry id 0).
#[test]
fn m3_missing_biomes_are_plains() {
    let biomes: Vec<String> = vec!["minecraft:badlands".into(), "minecraft:plains".into()];
    let mut data = ChunkData {
        chunk: mc_world::Chunk::new(mc_world::ChunkPos::new(0, 0), -64, 384, 0),
        block_entities: vec![],
        block_ticks: List::Empty,
        fluid_ticks: List::Empty,
        raw_extra: Compound::new(),
    };
    data.chunk.status = mc_world::ChunkStatus::Full;
    let mut raw = data.to_nbt(&biomes).unwrap();
    if let Some(Tag::List(List::Compound(s))) = raw.get_mut("sections") {
        s[7].shift_remove("biomes");
    }
    let out = ChunkData::from_nbt(raw, -64, 384, &biomes).unwrap().to_nbt(&biomes).unwrap();
    let Some(Tag::List(List::Compound(s))) = out.get("sections") else { panic!() };
    let s = s.iter().find(|s| s.get("Y") == Some(&Tag::Byte(3))).unwrap();
    let Some(Tag::Compound(b)) = s.get("biomes") else { panic!() };
    assert_eq!(b.get("palette"), Some(&Tag::List(List::String(vec!["minecraft:plains".into()]))));
}

/// m4: vanilla allows NBT nesting depth 512 (`NbtAccounter`).
#[test]
fn m4_deep_nbt_is_accepted() {
    let dir = tmp("m4depth");
    let mut deep = Compound::new();
    for _ in 0..300 {
        let mut c = Compound::new();
        c.insert("n".into(), Tag::Compound(deep));
        deep = c;
    }
    deep.insert("DataVersion".into(), Tag::Int(DATA_VERSION));
    let mut r = RegionFile::open(dir.join("r.0.0.mca"), false).unwrap();
    r.write_nbt(0, 0, &deep, Compression::Zlib).unwrap();
    assert_eq!(r.read_nbt(0, 0).expect("depth 300 decodes").unwrap(), deep);
    std::fs::remove_dir_all(dir).unwrap();
}
