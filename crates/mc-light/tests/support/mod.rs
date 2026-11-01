//! Differential-test support: load vanilla-saved chunks (blocks + saved light, including the
//! light-only sections above/below the world), relight them from scratch with mc-light the
//! way vanilla's chunk pipeline does, and compare nibble-for-nibble.
#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use mc_data::{Block, BlockState};
use mc_light::{DataLayer, LevelLight, LightChunkGetter, LightLayer, LAYER_BYTES};
use mc_nbt::Tag;
use mc_world::{Chunk, ChunkPos, ChunkStatus};

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("repo root")
}

pub type Nibbles = Box<[u8; LAYER_BYTES]>;

pub struct VChunk {
    pub chunk: Chunk,
    pub status: ChunkStatus,
    pub light_on: bool,
    pub sky: BTreeMap<i32, Nibbles>,
    pub block: BTreeMap<i32, Nibbles>,
}

#[derive(Clone, Copy, Debug)]
pub struct Dim {
    pub name: &'static str,
    pub min_y: i32,
    pub height: u32,
    pub has_sky: bool,
}
pub const OVERWORLD: Dim = Dim { name: "overworld", min_y: -64, height: 384, has_sky: true };
pub const NETHER: Dim = Dim { name: "the_nether", min_y: 0, height: 256, has_sky: false };
pub const END: Dim = Dim { name: "the_end", min_y: 0, height: 256, has_sky: false };

fn light_array(t: Option<&Tag>) -> Option<Nibbles> {
    let b = t?.as_byte_array()?;
    let mut a = Box::new([0u8; LAYER_BYTES]);
    if b.len() != LAYER_BYTES {
        return None;
    }
    for (o, &i) in a.iter_mut().zip(b) {
        *o = i as u8;
    }
    Some(a)
}

fn be32(b: &[u8], i: usize) -> usize {
    u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as usize
}

// vanilla RegionFileVersion: lz4-java block stream.
fn lz4_block_decode(mut bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while bytes.len() >= 21 && &bytes[..8] == b"LZ4Block" {
        let token = bytes[8];
        let n = u32::from_le_bytes(bytes[9..13].try_into().unwrap()) as usize;
        let size = u32::from_le_bytes(bytes[13..17].try_into().unwrap()) as usize;
        bytes = &bytes[21..];
        if n == 0 && size == 0 {
            break;
        }
        match token & 0xf0 {
            0x10 => out.extend_from_slice(&bytes[..n]),
            _ => out.extend(lz4_flex::block::decompress(&bytes[..n], size).expect("lz4")),
        }
        bytes = &bytes[n..];
    }
    out
}

fn decompress(kind: u8, payload: &[u8]) -> Vec<u8> {
    use std::io::Read;
    let mut out = Vec::new();
    match kind {
        1 => {
            flate2::read::GzDecoder::new(payload).read_to_end(&mut out).expect("gzip");
        }
        2 => {
            flate2::read::ZlibDecoder::new(payload).read_to_end(&mut out).expect("zlib");
        }
        3 => out.extend_from_slice(payload),
        4 => out = lz4_block_decode(payload),
        k => panic!("unknown chunk compression {k}"),
    }
    out
}

/// Every chunk NBT of a region file (`(x, z, root)`), including external `.mcc` chunks.
pub fn read_region(path: &Path) -> Vec<(i32, i32, mc_nbt::Compound)> {
    let bytes = std::fs::read(path).expect("read region");
    let name = path.file_name().unwrap().to_string_lossy().to_string();
    let parts: Vec<&str> = name.split('.').collect();
    let (rx, rz): (i32, i32) = (parts[1].parse().unwrap(), parts[2].parse().unwrap());
    let mut out = Vec::new();
    if bytes.len() < 8192 {
        return out;
    }
    for i in 0..1024 {
        let loc = be32(&bytes, i * 4);
        let (sector, count) = (loc >> 8, loc & 255);
        if sector < 2 || count == 0 {
            continue;
        }
        let (cx, cz) = (rx * 32 + (i % 32) as i32, rz * 32 + (i / 32) as i32);
        let start = sector * 4096;
        let len = be32(&bytes, start);
        let kind = bytes[start + 4];
        let raw = if kind & 128 != 0 {
            let ext = path.with_file_name(format!("c.{cx}.{cz}.mcc"));
            decompress(kind & 127, &std::fs::read(ext).expect("read mcc"))
        } else {
            decompress(kind, &bytes[start + 5..start + 4 + len])
        };
        let (_, tag, _) = mc_nbt::read_named(&raw, mc_nbt::ReadLimits::UNLIMITED).expect("nbt");
        if let Tag::Compound(c) = tag {
            out.push((cx, cz, c));
        }
    }
    out
}

fn block_state_of(t: &Tag) -> BlockState {
    let t = match t {
        Tag::Compound(c) if c.contains_key("") => c.get("").unwrap(),
        t => t,
    };
    match t {
        Tag::String(name) => Block::from_name(name).expect("block").default_state(),
        Tag::Compound(c) => {
            let block = Block::from_name(c.get("Name").or(c.get("id")).and_then(Tag::as_str).expect("name")).expect("block");
            let mut props = Vec::new();
            if let Some(Tag::Compound(p)) = c.get("Properties").or(c.get("properties")) {
                for (k, v) in p {
                    props.push((k.as_str(), v.as_str().expect("prop")));
                }
            }
            BlockState::from_properties(block, props).expect("state")
        }
        _ => panic!("bad block state"),
    }
}

/// Convert a chunk NBT (blocks, status, light flag, saved light).
pub fn chunk_from_nbt(cx: i32, cz: i32, raw: &mc_nbt::Compound, dim: Dim) -> VChunk {
    let mut chunk = Chunk::new(ChunkPos::new(cx, cz), dim.min_y, dim.height, 0);
    let status = raw.get("Status").and_then(Tag::as_str).and_then(ChunkStatus::from_name).expect("status");
    chunk.status = status;
    let light_on = matches!(raw.get("isLightOn"), Some(Tag::Byte(v)) if *v != 0);
    chunk.is_light_on = light_on;
    let mut sky = BTreeMap::new();
    let mut block = BTreeMap::new();
    if let Some(Tag::List(list)) = raw.get("sections") {
        for s in list.as_compounds() {
            let Some(Tag::Byte(y)) = s.get("Y") else { continue };
            let y = *y as i32;
            if let Some(a) = light_array(s.get("SkyLight")) {
                sky.insert(y, a);
            }
            if let Some(a) = light_array(s.get("BlockLight")) {
                block.insert(y, a);
            }
            let idx = y - (dim.min_y >> 4);
            if idx < 0 || idx as usize >= chunk.sections.len() {
                continue;
            }
            if let Some(Tag::Compound(bs)) = s.get("block_states") {
                let palette: Vec<u16> = bs
                    .get("palette")
                    .and_then(Tag::as_list)
                    .expect("palette")
                    .iter()
                    .map(|t| block_state_of(&t).0)
                    .collect();
                let data = bs.get("data").and_then(Tag::as_long_array);
                let section = &mut chunk.sections[idx as usize];
                section.blocks = mc_world::BlockContainer::from_disk(&palette, data, BlockState::COUNT);
                section.recount();
            }
        }
    }
    VChunk { chunk, status, light_on, sky, block }
}

/// Load every chunk of a dimension's region folder.
pub fn load_dimension(world: &Path, dim: Dim) -> HashMap<ChunkPos, VChunk> {
    let dir = world.join("dimensions/minecraft").join(dim.name).join("region");
    let mut out = HashMap::new();
    let Ok(rd) = std::fs::read_dir(&dir) else { return out };
    let mut files: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "mca"))
        .collect();
    files.sort();
    for f in files {
        for (cx, cz, raw) in read_region(&f) {
            out.insert(ChunkPos::new(cx, cz), chunk_from_nbt(cx, cz, &raw, dim));
        }
    }
    out
}

/// vanilla `getChunkForLighting`: chunks generated to at least `features`.
pub struct Getter<'a>(pub &'a HashMap<ChunkPos, VChunk>);
impl LightChunkGetter for Getter<'_> {
    fn chunk_for_lighting(&self, x: i32, z: i32) -> Option<&Chunk> {
        self.0.get(&ChunkPos::new(x, z)).filter(|c| c.status >= ChunkStatus::Features).map(|c| &c.chunk)
    }
}

/// Vanilla lit this chunk: status `light`+ and `isLightOn` (false after `--eraseCache` until
/// the chunk is loaded and lit again).
pub fn is_lit(c: &VChunk) -> bool {
    c.status >= ChunkStatus::Light && c.light_on
}

/// Relight from scratch following vanilla's statuses: chunks at `initialize_light`+ are
/// registered (sources + sections), chunks at `light`+ propagate their sources.
pub fn relight(chunks: &HashMap<ChunkPos, VChunk>, dim: Dim) -> (LevelLight, std::time::Duration, usize) {
    let getter = Getter(chunks);
    let mut keys: Vec<ChunkPos> = chunks.keys().copied().collect();
    keys.sort_by_key(|p| (p.x, p.z));
    let t0 = std::time::Instant::now();
    let mut engine = LevelLight::new(dim.min_y, dim.height, dim.has_sky);
    let init: Vec<(&Chunk, bool)> = keys
        .iter()
        .map(|p| &chunks[p])
        .filter(|c| c.status >= ChunkStatus::InitializeLight)
        .map(|c| (&c.chunk, false))
        .collect();
    engine.initialize_light(&init, &getter);
    let lit: Vec<(ChunkPos, bool)> = keys.iter().filter(|p| is_lit(&chunks[p])).map(|p| (*p, false)).collect();
    engine.light_chunks(&lit, &getter);
    (engine, t0.elapsed(), lit.len())
}

#[derive(Default, Debug, Clone)]
pub struct Stats {
    pub chunks: usize,
    pub chunks_exact: usize,
    pub sections: usize,
    pub sections_exact_saved_form: usize,
    pub sections_values_equal: usize,
    pub nibbles: u64,
    pub nibbles_equal: u64,
    /// Same values, but one side materialized a zero layer the other omitted.
    pub zero_materialization: usize,
    pub first_diffs: Vec<String>,
}

impl Stats {
    pub fn add(&mut self, o: &Stats) {
        self.chunks += o.chunks;
        self.chunks_exact += o.chunks_exact;
        self.sections += o.sections;
        self.sections_exact_saved_form += o.sections_exact_saved_form;
        self.sections_values_equal += o.sections_values_equal;
        self.nibbles += o.nibbles;
        self.nibbles_equal += o.nibbles_equal;
        self.zero_materialization += o.zero_materialization;
        for d in &o.first_diffs {
            if self.first_diffs.len() < 20 {
                self.first_diffs.push(d.clone());
            }
        }
    }
    pub fn nibble_rate(&self) -> f64 {
        if self.nibbles == 0 { 0.0 } else { self.nibbles_equal as f64 * 100.0 / self.nibbles as f64 }
    }
}

fn nib(a: &[u8; LAYER_BYTES], i: usize) -> u8 {
    (a[i >> 1] >> ((i & 1) * 4)) & 15
}

/// Effective values of every section of a column in vanilla's read semantics, from saved
/// layers plus the set of sections that have a layer (`exists`). Block: no layer → 0. Sky: no
/// layer → bottom row of the first layer above; above the top layer → 15.
fn effective(
    l: LightLayer,
    saved: &BTreeMap<i32, Nibbles>,
    exists: &dyn Fn(i32) -> bool,
    min: i32,
    max: i32,
) -> Vec<[u8; 4096]> {
    let mut out = vec![[0u8; 4096]; (max - min) as usize];
    let top = (min..max).rev().find(|&y| exists(y) || saved.contains_key(&y)).map(|y| y + 1);
    for sy in min..max {
        let o = &mut out[(sy - min) as usize];
        if let Some(a) = saved.get(&sy) {
            for (i, v) in o.iter_mut().enumerate() {
                *v = nib(a, i);
            }
            continue;
        }
        if l == LightLayer::Block || exists(sy) {
            continue; // absent layer → 0, or empty layer → 0
        }
        match top {
            Some(top) if sy < top => {
                let above = (sy + 1..top).find(|&y| exists(y) || saved.contains_key(&y));
                // first layer above empty → 0
                if let Some(a) = above.and_then(|y| saved.get(&y)) {
                    for (i, v) in o.iter_mut().enumerate() {
                        *v = nib(a, i & 255);
                    }
                }
            }
            _ => o.fill(15),
        }
    }
    out
}

/// Compare the engine's light with vanilla's saved light for one chunk.
pub fn compare_chunk(engine: &LevelLight, pos: ChunkPos, v: &VChunk, has_sky: bool) -> Stats {
    let mut st = Stats { chunks: 1, ..Default::default() };
    let (min, max) = (engine.min_light_section(), engine.max_light_section());
    let mut chunk_ok = true;
    let layers: &[LightLayer] = if has_sky { &[LightLayer::Block, LightLayer::Sky] } else { &[LightLayer::Block] };
    for &l in layers {
        let vsaved = if l == LightLayer::Sky { &v.sky } else { &v.block };
        let mut mine: BTreeMap<i32, Nibbles> = BTreeMap::new();
        let mut mine_exists = std::collections::BTreeSet::new();
        for sy in min..max {
            if let Some(d) = engine.data_layer(l, pos.x, sy, pos.z) {
                mine_exists.insert(sy);
                if !d.is_empty() {
                    mine.insert(sy, d.to_bytes());
                }
            }
        }
        let exists = |y: i32| mine_exists.contains(&y);
        let ev = effective(l, vsaved, &exists, min, max);
        let em = effective(l, &mine, &exists, min, max);
        for sy in min..max {
            st.sections += 1;
            let (a, b) = (vsaved.get(&sy), mine.get(&sy));
            if a == b {
                st.sections_exact_saved_form += 1;
            }
            let i = (sy - min) as usize;
            let eq = ev[i].iter().zip(em[i].iter()).filter(|(x, y)| x == y).count();
            st.nibbles += 4096;
            st.nibbles_equal += eq as u64;
            if eq == 4096 {
                st.sections_values_equal += 1;
                if a != b {
                    st.zero_materialization += 1;
                }
            } else {
                chunk_ok = false;
                if st.first_diffs.len() < 3 {
                    let k = (0..4096).find(|&k| ev[i][k] != em[i][k]).unwrap();
                    let (x, y, z) = (k & 15, k >> 8, (k >> 4) & 15);
                    st.first_diffs.push(format!(
                        "{:?} chunk {},{} section {sy}: {} nibbles differ; first at ({}, {}, {}) vanilla {} mcrs {} (vanilla saved: {}, mcrs layer: {})",
                        l,
                        pos.x,
                        pos.z,
                        4096 - eq,
                        pos.x * 16 + x as i32,
                        sy * 16 + y as i32,
                        pos.z * 16 + z as i32,
                        ev[i][k],
                        em[i][k],
                        a.is_some(),
                        engine.data_layer(l, pos.x, sy, pos.z).map_or("none", |d| if d.is_empty() { "empty" } else { "data" }),
                    ));
                }
            }
        }
    }
    if chunk_ok {
        st.chunks_exact += 1;
    }
    st
}

/// Chunks whose light vanilla has finalized: every chunk within `radius` (Chebyshev) is at
/// status `light` or later.
pub fn final_chunks(chunks: &HashMap<ChunkPos, VChunk>, radius: i32) -> Vec<ChunkPos> {
    let mut v: Vec<ChunkPos> = chunks
        .keys()
        .copied()
        .filter(|p| {
            (-radius..=radius).all(|dx| {
                (-radius..=radius).all(|dz| {
                    chunks.get(&ChunkPos::new(p.x + dx, p.z + dz)).is_some_and(is_lit)
                })
            })
        })
        .collect();
    v.sort_by_key(|p| (p.x, p.z));
    v
}

pub fn compare_all(engine: &LevelLight, chunks: &HashMap<ChunkPos, VChunk>, which: &[ChunkPos], has_sky: bool) -> Stats {
    let mut total = Stats::default();
    for p in which {
        total.add(&compare_chunk(engine, *p, &chunks[p], has_sky));
    }
    total
}

/// Saved vanilla light → `DataLayer`s (for load-path tests).
pub fn saved_layers(v: &VChunk) -> Vec<(i32, Option<DataLayer>, Option<DataLayer>)> {
    let mut ys: Vec<i32> = v.sky.keys().chain(v.block.keys()).copied().collect();
    ys.sort_unstable();
    ys.dedup();
    ys.into_iter()
        .map(|y| {
            (
                y,
                v.block.get(&y).map(|a| DataLayer::from_bytes(a.clone())),
                v.sky.get(&y).map(|a| DataLayer::from_bytes(a.clone())),
            )
        })
        .collect()
}

/// Emulate vanilla loading saved chunks: queue their saved light, `initialize_light` with
/// `lighted = isLightOn && status >= light` (the LIGHT step then does nothing for them).
pub fn load_path(chunks: &HashMap<ChunkPos, VChunk>, dim: Dim) -> LevelLight {
    let getter = Getter(chunks);
    let mut keys: Vec<ChunkPos> = chunks.keys().copied().collect();
    keys.sort_by_key(|p| (p.x, p.z));
    let mut engine = LevelLight::new(dim.min_y, dim.height, dim.has_sky);
    let mut init = Vec::new();
    for p in &keys {
        let v = &chunks[p];
        if v.status >= ChunkStatus::InitializeLight {
            engine.load_chunk_light(*p, saved_layers(v));
            init.push((&v.chunk, is_lit(v)));
        }
    }
    engine.initialize_light(&init, &getter);
    let lit: Vec<(ChunkPos, bool)> = keys.iter().filter(|p| is_lit(&chunks[p])).map(|p| (*p, true)).collect();
    engine.light_chunks(&lit, &getter);
    engine
}

#[derive(Clone, Copy, Debug)]
pub struct Change {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub old: mc_data::BlockState,
    pub new: mc_data::BlockState,
}

/// Every block that differs between two loads of the same world (chunks present in both).
pub fn block_diff(base: &HashMap<ChunkPos, VChunk>, post: &HashMap<ChunkPos, VChunk>) -> Vec<Change> {
    let mut out = Vec::new();
    let mut keys: Vec<ChunkPos> = base.keys().copied().filter(|p| post.contains_key(p)).collect();
    keys.sort_by_key(|p| (p.x, p.z));
    for p in keys {
        let (a, b) = (&base[&p].chunk, &post[&p].chunk);
        for (si, (sa, sb)) in a.sections.iter().zip(&b.sections).enumerate() {
            if sa.blocks == sb.blocks {
                continue;
            }
            let (va, vb) = (sa.blocks.to_values(), sb.blocks.to_values());
            for i in 0..4096 {
                if va[i] != vb[i] {
                    let (lx, ly, lz) = ((i & 15) as i32, (i >> 8) as i32, ((i >> 4) & 15) as i32);
                    out.push(Change {
                        x: p.x * 16 + lx,
                        y: a.min_y + si as i32 * 16 + ly,
                        z: p.z * 16 + lz,
                        old: mc_data::BlockState(va[i]),
                        new: mc_data::BlockState(vb[i]),
                    });
                }
            }
        }
    }
    out
}

/// vanilla `LevelChunk.setBlockState` + its light hooks.
pub fn apply_change(engine: &mut LevelLight, chunks: &mut HashMap<ChunkPos, VChunk>, c: &Change) {
    let v = chunks.get_mut(&ChunkPos::new(c.x >> 4, c.z >> 4)).expect("chunk");
    let si = ((c.y - v.chunk.min_y) >> 4) as usize;
    let was_empty = v.chunk.sections[si].has_only_air();
    let old = v.chunk.set_block((c.x & 15) as u32, c.y, (c.z & 15) as u32, c.new);
    assert_eq!(old, c.old);
    engine.block_changed(&v.chunk, c.x, c.y, c.z, old, c.new, was_empty);
}
