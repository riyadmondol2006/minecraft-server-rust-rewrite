//! Engine tests on synthetic chunks (no reference data needed).

use std::collections::HashMap;

use mc_data::BlockState;
use mc_light::{LevelLight, LightLayer};
use mc_world::{Chunk, ChunkPos, ChunkStatus};

const MIN_Y: i32 = -64;
const HEIGHT: u32 = 384;

fn st(s: &str) -> BlockState {
    BlockState::parse(s).unwrap_or_else(|| panic!("{s}"))
}

fn flat(pos: ChunkPos, top: i32) -> Chunk {
    let mut c = Chunk::new(pos, MIN_Y, HEIGHT, 0);
    c.status = ChunkStatus::Full;
    let stone = st("minecraft:stone");
    for y in MIN_Y..=top {
        for z in 0..16 {
            for x in 0..16 {
                c.set_block(x, y, z, stone);
            }
        }
    }
    c
}

/// `n`×`n` chunks around the origin, all flat stone up to `top`.
fn world(n: i32, top: i32) -> HashMap<ChunkPos, Chunk> {
    let mut m = HashMap::new();
    for x in -n..=n {
        for z in -n..=n {
            m.insert(ChunkPos::new(x, z), flat(ChunkPos::new(x, z), top));
        }
    }
    m
}

fn light_all(chunks: &HashMap<ChunkPos, Chunk>) -> LevelLight {
    let mut e = LevelLight::new(MIN_Y, HEIGHT, true);
    let mut keys: Vec<_> = chunks.keys().copied().collect();
    keys.sort_by_key(|p| (p.x, p.z));
    let init: Vec<_> = keys.iter().map(|p| (&chunks[p], false)).collect();
    e.initialize_light(&init, chunks);
    let lit: Vec<_> = keys.iter().map(|p| (*p, false)).collect();
    e.light_chunks(&lit, chunks);
    e
}

fn set(chunks: &mut HashMap<ChunkPos, Chunk>, e: &mut LevelLight, x: i32, y: i32, z: i32, s: BlockState) {
    let c = chunks.get_mut(&ChunkPos::new(x >> 4, z >> 4)).unwrap();
    let si = ((y - MIN_Y) >> 4) as usize;
    let was_empty = c.sections[si].has_only_air();
    let old = c.set_block((x & 15) as u32, y, (z & 15) as u32, s);
    e.block_changed(c, x, y, z, old, s, was_empty);
}

#[test]
fn torch_in_sealed_cave_is_a_diamond() {
    let mut chunks = world(1, 100);
    let mut e = light_all(&chunks);
    // carve a 15x9x15 cave around (8, 40, 8) and place a torch in it
    for x in 1..16 {
        for z in 1..16 {
            for y in 36..45 {
                set(&mut chunks, &mut e, x, y, z, BlockState::AIR);
            }
        }
    }
    set(&mut chunks, &mut e, 8, 40, 8, st("minecraft:torch"));
    e.run_updates(&chunks);
    for (x, y, z) in [(8, 40, 8), (9, 40, 8), (8, 44, 8), (2, 40, 8), (1, 36, 15), (15, 44, 1)] {
        let d = (x - 8i32).abs() + (y - 40i32).abs() + (z - 8i32).abs();
        let want = (14 - d).max(0) as u8;
        assert_eq!(e.light_value(LightLayer::Block, x, y, z), want, "at {x},{y},{z}");
    }
    // the cave is sealed: no sky light
    assert_eq!(e.light_value(LightLayer::Sky, 8, 40, 8), 0);
    // stone around it is dark
    assert_eq!(e.light_value(LightLayer::Block, 8, 46, 8), 0);
    // removing the torch removes all its light
    set(&mut chunks, &mut e, 8, 40, 8, BlockState::AIR);
    e.run_updates(&chunks);
    assert_eq!(e.light_value(LightLayer::Block, 9, 40, 8), 0);
    assert_eq!(e.light_value(LightLayer::Block, 2, 40, 8), 0);
}

#[test]
fn sky_light_open_ground_and_holes() {
    let mut chunks = world(1, 63);
    let mut e = light_all(&chunks);
    assert_eq!(e.light_value(LightLayer::Sky, 5, 64, 5), 15);
    assert_eq!(e.light_value(LightLayer::Sky, 5, 63, 5), 0);
    assert_eq!(e.light_value(LightLayer::Sky, 5, 300, 5), 15);
    // a 1x1 hole 4 deep: full sky light falls straight down
    for y in 60..64 {
        set(&mut chunks, &mut e, 5, y, 5, BlockState::AIR);
    }
    e.run_updates(&chunks);
    assert_eq!(e.light_value(LightLayer::Sky, 5, 60, 5), 15);
    // a side tunnel from the bottom of the hole: decays by 1 per block
    for x in 6..10 {
        set(&mut chunks, &mut e, x, 60, 5, BlockState::AIR);
    }
    e.run_updates(&chunks);
    assert_eq!(e.light_value(LightLayer::Sky, 6, 60, 5), 14);
    assert_eq!(e.light_value(LightLayer::Sky, 9, 60, 5), 11);
    // closing the hole with a bottom slab: its top face is empty, its bottom face is full, so
    // sky light no longer enters downwards
    set(&mut chunks, &mut e, 5, 63, 5, st("minecraft:oak_slab[type=bottom,waterlogged=false]"));
    e.run_updates(&chunks);
    assert_eq!(e.light_value(LightLayer::Sky, 5, 62, 5), 0);
    assert_eq!(e.light_value(LightLayer::Sky, 9, 60, 5), 0);
    // a top slab instead lets nothing in either (full top face)
    set(&mut chunks, &mut e, 5, 63, 5, st("minecraft:oak_slab[type=top,waterlogged=false]"));
    e.run_updates(&chunks);
    assert_eq!(e.light_value(LightLayer::Sky, 5, 62, 5), 0);
    // glass passes sky light unchanged (dampening 0, source continues down)
    set(&mut chunks, &mut e, 5, 63, 5, st("minecraft:glass"));
    e.run_updates(&chunks);
    assert_eq!(e.light_value(LightLayer::Sky, 5, 62, 5), 15);
    assert_eq!(e.light_value(LightLayer::Sky, 9, 60, 5), 11);
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn range(&mut self, lo: i32, hi: i32) -> i32 {
        lo + (self.next() % (hi - lo) as u64) as i32
    }
}

/// Random edits applied incrementally must give exactly the light of a fresh relight.
#[test]
fn incremental_equals_from_scratch_random_edits() {
    let palette = [
        BlockState::AIR,
        st("minecraft:stone"),
        st("minecraft:glowstone"),
        st("minecraft:torch"),
        st("minecraft:glass"),
        st("minecraft:oak_leaves[distance=7,persistent=true,waterlogged=false]"),
        st("minecraft:oak_slab[type=bottom,waterlogged=false]"),
        st("minecraft:oak_slab[type=top,waterlogged=false]"),
        st("minecraft:stone_stairs[facing=east,half=bottom,shape=straight,waterlogged=false]"),
        st("minecraft:water[level=0]"),
        st("minecraft:lava[level=0]"),
        st("minecraft:snow[layers=3]"),
    ];
    let mut rng = Rng(0x9E3779B97F4A7C15);
    let mut chunks = world(2, 40);
    let mut e = light_all(&chunks);
    for round in 0..6 {
        for _ in 0..400 {
            let (x, z) = (rng.range(-24, 40), rng.range(-24, 40));
            // terrain edits, cave edits, and floating blocks high up (empty sections between)
            let y = match rng.range(0, 3) {
                0 => rng.range(30, 48),
                1 => rng.range(-60, 30),
                _ => rng.range(150, 260),
            };
            let mut s = palette[rng.range(0, palette.len() as i32) as usize];
            // Vanilla is path-dependent for blocks that use their shape (slabs, stairs, snow)
            // floating over an all-air section: `ChunkSkyLightSources.fillFrom` resets the top
            // state when it enters an empty section, `update` does not (verified on the official
            // server, see README). Keep those blocks out of the floating zone.
            if y >= 150 && mc_light::props::use_shape_for_light_occlusion(s) {
                s = st("minecraft:glass");
            }
            set(&mut chunks, &mut e, x, y, z, s);
            if rng.range(0, 50) == 0 {
                e.run_updates(&chunks);
            }
        }
        e.run_updates(&chunks);
        let fresh = light_all(&chunks);
        for p in chunks.keys() {
            let (a, b) = (e.sky_sources(*p).unwrap(), fresh.sky_sources(*p).unwrap());
            for z in 0..16 {
                for x in 0..16 {
                    assert_eq!(
                        a.lowest_source_y(x, z),
                        b.lowest_source_y(x, z),
                        "round {round}: sources differ at chunk {p} local {x},{z}; column: {:?}",
                        (25..50)
                            .rev()
                            .map(|y| chunks[p].get_block(x as u32, y, z as u32).block().name().trim_start_matches("minecraft:"))
                            .collect::<Vec<_>>()
                    );
                }
            }
        }
        for (p, _) in chunks.iter().filter(|(p, _)| p.x.abs() <= 1 && p.z.abs() <= 1) {
            for sy in e.min_light_section()..e.max_light_section() {
                for l in [LightLayer::Block, LightLayer::Sky] {
                    let a = e.data_layer(l, p.x, sy, p.z).map(|d| d.to_bytes());
                    let b = fresh.data_layer(l, p.x, sy, p.z).map(|d| d.to_bytes());
                    if a != b {
                        // presence may differ only for all-zero layers; values must be equal
                        let zero = [0u8; 2048];
                        let za = a.as_deref().is_none_or(|a| a == &zero);
                        let zb = b.as_deref().is_none_or(|b| b == &zero);
                        if !(za && zb) {
                            let (a, b) = (a.unwrap_or_else(|| Box::new([0; 2048])), b.unwrap_or_else(|| Box::new([0; 2048])));
                            let k = (0..4096).find(|&k| (a[k >> 1] >> ((k & 1) * 4)) & 15 != (b[k >> 1] >> ((k & 1) * 4)) & 15).unwrap();
                            let n = (0..4096).filter(|&k| (a[k >> 1] >> ((k & 1) * 4)) & 15 != (b[k >> 1] >> ((k & 1) * 4)) & 15).count();
                            panic!(
                                "round {round}: {l:?} {p} section {sy}: {n} nibbles differ, first local x{} y{} z{}: incremental {} fresh {}",
                                k & 15,
                                k >> 8,
                                (k >> 4) & 15,
                                (a[k >> 1] >> ((k & 1) * 4)) & 15,
                                (b[k >> 1] >> ((k & 1) * 4)) & 15
                            );
                        }
                    }
                    for y in 0..16 {
                        for z in 0..16 {
                            for x in 0..16 {
                                let (wx, wy, wz) = (p.x * 16 + x, sy * 16 + y, p.z * 16 + z);
                                assert_eq!(
                                    e.light_value(l, wx, wy, wz),
                                    fresh.light_value(l, wx, wy, wz),
                                    "round {round}: {l:?} at {wx},{wy},{wz}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn unload_and_reload_restores_saved_light() {
    let mut chunks = world(2, 63);
    let mut e = light_all(&chunks);
    set(&mut chunks, &mut e, 3, 64, 3, st("minecraft:glowstone"));
    e.run_updates(&chunks);
    let pos = ChunkPos::new(0, 0);
    let saved = e.saved_sections(pos);
    let before = e.packet_data(pos, None, None);
    assert!(saved.iter().any(|s| s.block_light.is_some()));
    e.unload_chunk(pos);
    e.run_updates(&chunks);
    // vanilla keeps a column's layers while a neighbouring loaded chunk has a non-empty section
    // next to them; the column itself is no longer lit and its sources are gone
    assert!(!e.light_on_in_column(pos));
    assert!(e.sky_sources(pos).is_none());
    let layers = saved
        .into_iter()
        .map(|s| (s.y, s.block_light.map(mc_light::DataLayer::from_bytes), s.sky_light.map(mc_light::DataLayer::from_bytes)));
    e.load_chunk_light(pos, layers);
    e.initialize_light(&[(&chunks[&pos], true)], &chunks);
    e.light_chunks(&[(pos, true)], &chunks);
    assert_eq!(e.packet_data(pos, None, None), before);
    assert_eq!(e.light_value(LightLayer::Block, 4, 64, 3), 14);
}

#[test]
fn unloading_an_isolated_chunk_drops_its_light() {
    let mut chunks = HashMap::new();
    chunks.insert(ChunkPos::new(0, 0), flat(ChunkPos::new(0, 0), 63));
    let mut e = light_all(&chunks);
    assert!(e.data_layer(LightLayer::Sky, 0, 4, 0).is_some());
    assert!(e.column_count() > 0);
    e.unload_chunk(ChunkPos::new(0, 0));
    e.run_updates(&chunks);
    for sy in e.min_light_section()..e.max_light_section() {
        assert!(e.data_layer(LightLayer::Sky, 0, sy, 0).is_none());
        assert!(e.data_layer(LightLayer::Block, 0, sy, 0).is_none());
    }
    // neighbour columns only held layers because of this chunk: once the pending
    // affected-section notifications are drained, no state is left
    assert!(!e.take_affected_sections(LightLayer::Sky).is_empty());
    e.take_affected_sections(LightLayer::Block);
    assert_eq!(e.column_count(), 0);
}

#[test]
fn packet_masks_for_flat_world() {
    // stone up to y=63: sections -4..=3 non-empty (light sections -5..=4 have layers)
    let chunks = world(1, 63);
    let e = light_all(&chunks);
    let p = e.packet_data(ChunkPos::new(0, 0), None, None);
    let bits = |w: &[u64]| -> Vec<usize> { (0..64).filter(|&i| w.first().is_some_and(|v| v >> i & 1 == 1)).collect() };
    // sky: data in section 4 (light index 9, open air with 15) and in section 3? No: all
    // stone below y=64 is dark. Layers exist for light indices 0..=9.
    assert_eq!(bits(&p.sky_y_mask), vec![9]);
    assert_eq!(bits(&p.empty_sky_y_mask), (0..9).collect::<Vec<_>>());
    assert_eq!(bits(&p.block_y_mask), Vec::<usize>::new());
    assert_eq!(bits(&p.empty_block_y_mask), (0..10).collect::<Vec<_>>());
    assert!(p.sky_updates[0].iter().all(|&b| b == 0xFF));
    let changed = {
        let mut e = e.clone();
        e.take_changed_filters()
    };
    assert!(!changed.is_empty());
}

#[test]
fn dimension_without_sky() {
    let chunks = world(1, 63);
    let mut e = LevelLight::new(MIN_Y, HEIGHT, false);
    let init: Vec<_> = chunks.values().map(|c| (c, false)).collect();
    e.initialize_light(&init, &chunks);
    let lit: Vec<_> = chunks.keys().map(|p| (*p, false)).collect();
    e.light_chunks(&lit, &chunks);
    assert_eq!(e.light_value(LightLayer::Sky, 0, 100, 0), 0);
    assert!(e.data_layer(LightLayer::Sky, 0, 4, 0).is_none());
    let p = e.packet_data(ChunkPos::new(0, 0), None, None);
    assert!(p.sky_y_mask.is_empty() && p.empty_sky_y_mask.is_empty());
}
