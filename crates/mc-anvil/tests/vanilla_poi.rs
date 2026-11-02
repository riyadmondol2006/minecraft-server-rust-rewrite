//! POI differential tests against the official server: a world with a generated village and
//! hand-placed POI blocks (`run/storage2/poiworld`, made by `run/storage2/tools/poi_gen.sh`) and the
//! POI tables dumped from the 26.3 jar (`run/storage2/poidump.txt`, `tools/PoiDump.java`).
use mc_anvil::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn run_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/storage2")
}
fn poi_dir() -> PathBuf {
    run_dir().join("poiworld/world/dimensions/minecraft/overworld/poi")
}

#[test]
fn poi_tables_match_the_jar() {
    let Ok(dump) = std::fs::read_to_string(run_dir().join("poidump.txt")) else {
        eprintln!("skipped: no poidump.txt");
        return;
    };
    let mut types = BTreeMap::new();
    let mut states = BTreeMap::new();
    for line in dump.lines() {
        let p: Vec<&str> = line.split(' ').collect();
        match p[0] {
            "TYPE" => {
                types.insert(p[1].to_string(), (p[2].parse::<i32>().unwrap(), p[3].parse::<i32>().unwrap()));
            }
            "STATE" => {
                states.insert(p[1].parse::<u32>().unwrap(), p[2].to_string());
            }
            _ => {}
        }
    }
    assert_eq!(types.len(), POI_TYPES.len());
    for t in POI_TYPES {
        assert_eq!(types.get(t.id), Some(&(t.max_tickets, t.valid_range)), "{}", t.id);
    }
    let mut checked = 0;
    for id in 0..35_723u32 {
        let state = mc_data::BlockState::from_id(id).unwrap();
        let ours = poi_type_for_state(state).map(|t| t.id.to_string());
        assert_eq!(ours, states.get(&id).cloned(), "block state {id} {state}");
        checked += 1;
    }
    eprintln!("compared {checked} block states ({} with a POI) and {} types", states.len(), types.len());
}

#[test]
fn typed_poi_round_trips_vanilla_files_and_matches_blocks() {
    let dir = poi_dir();
    if !dir.exists() {
        eprintln!("skipped: no poiworld");
        return;
    }
    let world = dir.parent().unwrap().parent().unwrap().parent().unwrap().parent().unwrap().to_path_buf();
    let storage = PoiStorage::open(&world, "minecraft:overworld", false).unwrap();
    let chunks = storage.chunks().unwrap();
    assert!(!chunks.is_empty());
    let copy = std::env::temp_dir().join(format!("mcrs-poi-rt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&copy);
    let out = PoiStorage::open(&copy, "minecraft:overworld", false).unwrap();
    std::fs::create_dir_all(out.directory()).unwrap();
    let raw_store = RegionStorage::new(dir.clone(), false);
    let region_store = RegionStorage::new(dir.parent().unwrap().join("region"), false);
    let biomes: Vec<String> = {
        let reg = mc_registry::DataRegistries::load(&mc_registry::DirSource::new(run_dir().join("../../reference/generated"))).unwrap();
        reg.entry_names("minecraft:worldgen/biome").unwrap().into_iter().map(String::from).collect()
    };
    let (mut records, mut sections, mut by_type) = (0usize, 0usize, BTreeMap::<String, usize>::new());
    let mut block_matches = 0usize;
    let mut unloaded = 0usize;
    let mut mismatches = Vec::new();
    for (cx, cz) in &chunks {
        let raw = raw_store.read(*cx, *cz).unwrap().unwrap();
        let typed = PoiChunk::from_nbt(&raw).unwrap();
        assert_eq!(typed.to_nbt(), raw, "typed -> NBT differs for chunk {cx},{cz}");
        let problems: Vec<_> = typed.validate().into_iter().filter(|p| !p.contains("duplicate")).collect();
        assert!(problems.is_empty(), "{cx},{cz}: {problems:?}");
        sections += typed.sections.len();
        for r in typed.records() {
            records += 1;
            *by_type.entry(r.poi_type.clone()).or_default() += 1;
        }
        out.write(*cx, *cz, &typed).unwrap();
        assert_eq!(out.read(*cx, *cz).unwrap().unwrap(), typed);
        // records correspond to blocks in the chunk data of the same world
        match region_store.read(*cx, *cz).unwrap() {
            Some(raw_chunk) => match ChunkData::from_nbt(raw_chunk, -64, 384, &biomes) {
                Ok(chunk) => {
                    for r in typed.records() {
                        let st = chunk.chunk.get_block((r.pos[0] & 15) as u32, r.pos[1], (r.pos[2] & 15) as u32);
                        let expect = poi_type_for_state(st).map(|t| t.id);
                        if expect == Some(r.poi_type.as_str()) {
                            block_matches += 1;
                        } else {
                            mismatches.push((r.pos, r.poi_type.clone(), st.to_string()));
                        }
                    }
                }
                Err(_) => unloaded += 1, // proto-chunk status the typed bridge does not support
            },
            None => unloaded += 1,
        }
    }
    assert_eq!(out.chunks().unwrap(), chunks);
    eprintln!(
        "{} chunks, {sections} sections, {records} records, {block_matches} verified against blocks, {unloaded} chunks without typed block data; types: {by_type:?}",
        chunks.len()
    );
    // vanilla keeps a stale POI where my overlapping bed `/setblock`s broke the bed (the server's
    // PoiManager.checkConsistencyWithBlocks repairs such records on the next load)
    eprintln!("stale records: {mismatches:?}");
    assert!(mismatches.iter().all(|(p, t, _)| p[1] == 64 && p[2] == 30 && t == "minecraft:home"), "{mismatches:?}");
    assert!(block_matches + mismatches.len() == records || unloaded > 0);
    assert!(records > 100 && by_type.len() >= 10);
    std::fs::remove_dir_all(copy).unwrap();
}
