use std::collections::HashMap;

use mc_data::BlockState;
use mc_light::{LightLayer, props};
use mc_world::palette::Storage;

use super::protocol::*;
use super::*;

fn st(s: &str) -> BlockState {
    BlockState::parse(s).unwrap_or_else(|| panic!("{s}"))
}

/// The vanilla table in the form the mod sends (mc-data ids = vanilla registry ids).
fn vanilla_table() -> &'static props::LightTable {
    let t = props::table();
    let mut p = Vec::new();
    let mut faces = Vec::new();
    for id in 0..BlockState::COUNT {
        let s = t.get(BlockState(id as u16));
        p.push(i32::from(s.dampening) | i32::from(s.emission) << 4 | i32::from(s.empty_shape()) << 8 | i32::from(s.use_shape()) << 9);
        faces.extend(s.faces.iter().map(|&f| i32::from(f)));
    }
    let n = t.face_count();
    let mut occ = Vec::with_capacity(n * n);
    for a in 0..n {
        for b in 0..n {
            occ.push(u8::from(t.face_occludes(a as u16, b as u16)));
        }
    }
    table::build(&p, &faces, &occ, n).unwrap()
}

fn encode_chunk(out: &mut Vec<i64>, c: &Chunk, owner: &LevelLight) {
    out.push(TAG_CHUNK);
    out.push(pack_chunk(c.pos.x, c.pos.z));
    for s in &c.sections {
        match s.blocks.storage() {
            Storage::Single(v) => out.extend([SECTION_SINGLE | 1 << 16, i64::from(*v)]),
            Storage::Indirect { bits, palette, data } => {
                out.push(SECTION_INDIRECT | i64::from(*bits) << 8 | (palette.len() as i64) << 16 | (data.len() as i64) << 32);
                out.extend(palette.iter().map(|&v| i64::from(v)));
                out.extend(data.iter().map(|&w| w as i64));
            }
            Storage::Direct { bits, data } => {
                out.push(SECTION_DIRECT | i64::from(*bits) << 8 | (data.len() as i64) << 32);
                out.extend(data.iter().map(|&w| w as i64));
            }
        }
    }
    let s = owner.sky_sources(c.pos).unwrap();
    for z in 0..16 {
        for x in 0..16 {
            out.push(i64::from(s.lowest_source_y(x, z)));
        }
    }
}

fn encode_layer(out: &mut Vec<i64>, l: LightLayer, cx: i32, sy: i32, cz: i32, d: Option<&DataLayer>) {
    out.extend([TAG_LAYER, l as i64, pack_section(cx, sy, cz)]);
    match d {
        None => out.push(LAYER_ABSENT),
        Some(d) => match d.raw() {
            None => out.extend([LAYER_FILLED, i64::from(d.get(0, 0, 0))]),
            Some(bytes) => {
                out.push(LAYER_DATA);
                out.extend(bytes.as_chunks::<8>().0.iter().map(|&b| i64::from_le_bytes(b)));
            }
        },
    }
}

struct World {
    chunks: HashMap<ChunkPos, Chunk>,
    owner: LevelLight,
}

fn world() -> World {
    let mut chunks = HashMap::new();
    for cx in -2..=2 {
        for cz in -2..=2 {
            let mut c = Chunk::new(ChunkPos::new(cx, cz), -16, 64, 0);
            for x in 0..16 {
                for z in 0..16 {
                    for y in -16..12 {
                        c.set_block(x, y, z, st("minecraft:stone"));
                    }
                }
            }
            if (cx, cz) == (1, 0) {
                c.set_block(4, 12, 4, st("minecraft:glowstone"));
            }
            chunks.insert(c.pos, c);
        }
    }
    let mut owner = LevelLight::new(-16, 64, true);
    let list: Vec<(&Chunk, bool)> = chunks.values().map(|c| (c, false)).collect();
    owner.initialize_light(&list, &chunks);
    let positions: Vec<(ChunkPos, bool)> = chunks.keys().map(|&p| (p, false)).collect();
    owner.light_chunks(&positions, &chunks);
    let _ = owner.take_changed_filters();
    World { chunks, owner }
}

/// Mirror the owner's whole state into a fresh engine through the record protocol.
fn mirror_of(w: &World) -> Engine {
    let mut e = Engine::new(-16, 64, true, vanilla_table(), u32::from(st("minecraft:bedrock").0), 0).unwrap();
    let mut input = Vec::new();
    for (pos, c) in &w.chunks {
        encode_chunk(&mut input, c, &w.owner);
        for l in [LightLayer::Block, LightLayer::Sky] {
            for sy in w.owner.min_light_section()..w.owner.max_light_section() {
                encode_layer(&mut input, l, pos.x, sy, pos.z, w.owner.mirror_layer(l, pos.x, sy, pos.z));
            }
        }
        input.extend([TAG_LIGHT_ON, pack_chunk(pos.x, pos.z), i64::from(w.owner.light_on_in_column(*pos))]);
    }
    // every column holds non-empty sections up to y 11 plus light-only sections up to 0
    let top = w.owner.max_light_section();
    for pos in w.chunks.keys() {
        let sky_top =
            (w.owner.min_light_section()..top).rev().find(|&sy| w.owner.mirror_layer(LightLayer::Sky, pos.x, sy, pos.z).is_some()).unwrap()
                + 1;
        input.extend([TAG_SKY_TOP, pack_chunk(pos.x, pos.z), 1, i64::from(sky_top)]);
    }
    input.extend([TAG_LOWEST_Y, i64::from(w.owner.min_light_section())]);
    assert!(e.run(&input).unwrap().is_empty());
    e
}

struct Output {
    count: i64,
    written: Vec<(i64, Vec<i64>)>,
    affected: Vec<i64>,
}

fn decode(out: &[i64]) -> Vec<Output> {
    let mut r = Reader::new(out);
    let mut v = Vec::new();
    while !r.done() {
        let _layer = r.read().unwrap();
        let count = r.read().unwrap();
        let (nw, na) = (r.read().unwrap() as usize, r.read().unwrap() as usize);
        let mut written = Vec::new();
        for _ in 0..nw {
            let key = r.read().unwrap();
            written.push((key, r.take(LAYER_LONGS).unwrap().to_vec()));
        }
        let affected = r.take(na).unwrap().to_vec();
        v.push(Output { count, written, affected });
    }
    v
}

#[test]
fn protocol_propagation_matches_mc_light() {
    let mut w = world();
    let mut e = mirror_of(&w);
    // dig a shaft from the surface, put a torch at its bottom, roof part of it with a slab
    let mut edits = Vec::new();
    for y in 2..12 {
        edits.push((5, y, 6, BlockState::AIR));
    }
    edits.push((5, 2, 6, st("minecraft:torch")));
    edits.push((5, 11, 6, st("minecraft:stone_slab[type=top,waterlogged=false]")));
    edits.push((15, 8, 6, BlockState::AIR));
    // a second shaft open to the sky, crossing into the neighbour at x = 16
    for y in 4..12 {
        edits.push((15, y, 12, BlockState::AIR));
    }
    edits.push((8, 12, 8, st("minecraft:oak_slab[type=bottom,waterlogged=false]")));
    let mut input = Vec::new();
    for cx in -2..=2 {
        for cz in -2..=2 {
            input.extend([TAG_CHUNK_KEEP, pack_chunk(cx, cz)]);
        }
    }
    for &(x, y, z, s) in &edits {
        let c = w.chunks.get_mut(&ChunkPos::new(0, 0)).unwrap();
        let old = c.get_block(x as u32, y, z as u32);
        c.set_block(x as u32, y, z as u32, s);
        w.owner.block_changed(&w.chunks[&ChunkPos::new(0, 0)], x, y, z, old, s, false);
        input.extend([TAG_BLOCK, pack_block(x, y, z), i64::from(s.0)]);
        let lowest = w.owner.sky_sources(ChunkPos::new(0, 0)).unwrap().lowest_source_y(x as usize, z as usize);
        input.extend([TAG_SOURCE_COLUMN, pack_block(x, y, z), i64::from(lowest)]);
    }
    let mut nodes: Vec<i64> = edits.iter().map(|&(x, y, z, _)| pack_block(x, y, z)).collect();
    nodes.sort_unstable();
    nodes.dedup();
    for l in [0i64, 1] {
        input.extend([TAG_PROPAGATE, l, 0, 0, nodes.len() as i64]);
        input.extend_from_slice(&nodes);
    }
    let owner_count = w.owner.run_updates(&w.chunks);
    let out = decode(&e.run(&input).unwrap());
    assert_eq!(out.len(), 2);
    assert_eq!(out[0].count + out[1].count, owner_count as i64);
    for (o, l) in out.iter().zip([LightLayer::Block, LightLayer::Sky]) {
        assert!(!o.written.is_empty(), "{l:?} wrote nothing (count {}, owner {owner_count}, affected {})", o.count, o.affected.len());
        let mut owner_affected: Vec<i64> = w.owner.take_affected_sections(l).into_iter().map(|(x, y, z)| pack_section(x, y, z)).collect();
        owner_affected.sort_unstable();
        assert_eq!(owner_affected, o.affected, "{l:?}");
        for (key, data) in &o.written {
            let (cx, sy, cz) = unpack_section(*key);
            let expect = w.owner.mirror_layer(l, cx, sy, cz).and_then(DataLayer::raw).unwrap();
            let got: Vec<u8> = data.iter().flat_map(|w| w.to_le_bytes()).collect();
            assert_eq!(&got[..], &expect[..], "{l:?} section {cx} {sy} {cz}");
        }
        // every section the owner holds is identical in the mirror
        for pos in w.chunks.keys() {
            for sy in w.owner.min_light_section()..w.owner.max_light_section() {
                assert_eq!(w.owner.mirror_layer(l, pos.x, sy, pos.z), e.light.mirror_layer(l, pos.x, sy, pos.z));
            }
        }
    }
}

#[test]
fn reads_outside_the_synced_area_fail_the_batch() {
    let w = world();
    let mut e = mirror_of(&w);
    // only the chunk itself is named: propagation from its border must touch a neighbour
    let mut input = vec![TAG_CHUNK_KEEP, pack_chunk(0, 0), TAG_BLOCK, pack_block(0, 11, 0), 0];
    input.extend([TAG_PROPAGATE, 1, 0, 0, 1, pack_block(0, 11, 0)]);
    let err = e.run(&input).unwrap_err();
    assert!(err.to_string().contains("outside the synced area"), "{err}");
}

#[test]
fn malformed_streams_are_errors() {
    let w = world();
    let mut e = mirror_of(&w);
    for input in [
        vec![99],
        vec![TAG_CHUNK_KEEP],
        vec![TAG_CHUNK_KEEP, pack_chunk(40, 40)],
        vec![TAG_BLOCK, pack_block(0, 0, 0), 1 << 20],
        vec![TAG_BLOCK, pack_block(1000, 0, 0), 1],
        vec![TAG_LAYER, 2, 0, LAYER_ABSENT],
        vec![TAG_LAYER, 0, 0, LAYER_FILLED, 16],
        vec![TAG_LAYER, 0, 0, LAYER_DATA, 0],
        vec![TAG_PROPAGATE, 0, i64::MAX, 0, 0],
        vec![TAG_PROPAGATE, 0, 5, 0, 0, 1],
    ] {
        assert!(e.run(&input).is_err(), "{input:?}");
    }
    assert!(Engine::new(1, 64, true, vanilla_table(), 0, 0).is_err());
    assert!(Engine::new(0, 64, true, vanilla_table(), 1 << 20, 0).is_err());
}

#[test]
fn handles() {
    let id = create_handle(Engine::new(0, 256, false, vanilla_table(), 0, 0).unwrap()).unwrap();
    assert_eq!(with_handle(id, |e| Ok(e.stats()[0])).unwrap(), 0);
    destroy_handle(id).unwrap();
    assert!(with_handle(id, |_| Ok(())).is_err());
    assert!(destroy_handle(id).is_err());
}
