//! vanilla 26.3 carvers: `WorldCarver` (`cave`, `canyon`), `CarvingMask` and
//! `NoiseBasedChunkGenerator.generateCarvers` / `applyCarvingMask`. In 26.3 carving is the last
//! part of the `terrain` step: every carver of the 17x17 source chunks writes into one mask, which
//! is then applied once through the chunk's aquifer (density 0).

use mc_data::{Block, BlockState};
use mc_world::ChunkPos;
use serde_json::Value;

use crate::density::DfError;
use crate::density::parse::{Loader, PResult};
use crate::mth;
use crate::random::{LegacyRandom, Rng, WorldgenRandom};
use crate::valueprov::{
    FloatProvider, GenContext, HeightProvider, IntProvider, get, get_f32, get_i32, opt_bool, random_between, type_name,
};

fn err<T>(m: impl Into<String>) -> PResult<T> {
    Err(DfError(m.into()))
}

/// vanilla: `Mth.sin` (65536-entry float table).
pub fn sin(v: f64) -> f32 {
    table()[(((v * SIN_SCALE) as i64) & 65535) as usize]
}

/// vanilla: `Mth.cos`.
pub fn cos(v: f64) -> f32 {
    table()[(((v * SIN_SCALE + 16384.0) as i64) & 65535) as usize]
}

const SIN_SCALE: f64 = 10430.378350470453;

fn table() -> &'static [f32; 65536] {
    static T: std::sync::OnceLock<Box<[f32; 65536]>> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut t = Box::new([0f32; 65536]);
        for (i, v) in t.iter_mut().enumerate() {
            *v = (i as f64 / SIN_SCALE).sin() as f32;
        }
        t
    })
}

/// vanilla: `CarvingMask` (a bit set indexed `(y - minY) + (z + x * 16) * height`).
pub struct CarvingMask {
    min_y: i32,
    max_y: i32,
    height: i32,
    bits: Vec<u64>,
}

impl CarvingMask {
    pub fn new(min_y: i32, max_y: i32) -> CarvingMask {
        let height = (max_y - min_y + 1).max(0);
        CarvingMask { min_y, max_y, height, bits: vec![0; (256 * height as usize).div_ceil(64)] }
    }
    pub fn min_y(&self) -> i32 {
        self.min_y
    }
    pub fn max_y(&self) -> i32 {
        self.max_y
    }
    #[inline]
    pub fn carve(&mut self, x: i32, y: i32, z: i32) {
        let i = ((y - self.min_y) + (z + (x << 4)) * self.height) as usize;
        self.bits[i >> 6] |= 1 << (i & 63);
    }
    pub fn is_empty(&self) -> bool {
        self.bits.iter().all(|&w| w == 0)
    }
    fn next_set(&self, from: usize) -> Option<usize> {
        let mut w = from >> 6;
        if w >= self.bits.len() {
            return None;
        }
        let mut word = self.bits[w] & (!0u64 << (from & 63));
        loop {
            if word != 0 {
                return Some((w << 6) + word.trailing_zeros() as usize);
            }
            w += 1;
            if w >= self.bits.len() {
                return None;
            }
            word = self.bits[w];
        }
    }
    fn next_clear(&self, from: usize) -> usize {
        let mut w = from >> 6;
        if w >= self.bits.len() {
            return from;
        }
        let mut word = !self.bits[w] & (!0u64 << (from & 63));
        loop {
            if word != 0 {
                return (w << 6) + word.trailing_zeros() as usize;
            }
            w += 1;
            if w >= self.bits.len() {
                return w << 6;
            }
            word = !self.bits[w];
        }
    }
    /// vanilla: `CarvingMask.visit` — runs of set bits in index order, split per column:
    /// `(x, z, bottomY, topY)`.
    pub fn segments(&self) -> Vec<(i32, i32, i32, i32)> {
        let mut out = Vec::new();
        if self.height <= 0 {
            return out;
        }
        let h = self.height as usize;
        let mut next = self.next_set(0);
        while let Some(start) = next {
            let end = self.next_clear(start) - 1;
            let (sc, ec) = (start / h, end / h);
            for column in sc..=ec {
                let base = column * h;
                let bottom = start.saturating_sub(base) as i32 + self.min_y;
                let top = (end - base).min(h - 1) as i32 + self.min_y;
                out.push((((column >> 4) & 15) as i32, (column & 15) as i32, bottom, top));
            }
            next = self.next_set(end + 1);
        }
        out
    }
}

/// vanilla: `CaveWorldCarver`.
#[derive(Debug)]
pub struct CaveCarver {
    probability: f32,
    y: HeightProvider,
    count: IntProvider,
    thickness: FloatProvider,
    weird_thickness_bias: bool,
    room_vertical_radius_multiplier: FloatProvider,
    horizontal_radius_multiplier: FloatProvider,
    vertical_radius_multiplier: FloatProvider,
    start_vertical_radius_multiplier: FloatProvider,
    floor_level: FloatProvider,
}

/// vanilla: `CanyonWorldCarver` (+ `Shape`).
#[derive(Debug)]
pub struct CanyonCarver {
    probability: f32,
    y: HeightProvider,
    vertical_rotation: FloatProvider,
    distance_factor: FloatProvider,
    thickness: FloatProvider,
    width_smoothness: i32,
    horizontal_radius_factor: FloatProvider,
    vertical_radius_default_factor: f32,
    vertical_radius_center_factor: f32,
    y_scale: FloatProvider,
}

#[derive(Debug)]
pub enum Carver {
    Cave(CaveCarver),
    Canyon(CanyonCarver),
}

fn probability(v: &Value) -> PResult<f32> {
    let p = get_f32(v, "probability")?;
    if !(0.0..=1.0).contains(&p) {
        return err("probability must be in [0, 1]");
    }
    Ok(p)
}

impl Carver {
    /// `WorldCarver.DIRECT_CODEC`.
    pub fn parse(v: &Value) -> PResult<Carver> {
        match type_name(v)?.as_str() {
            "minecraft:cave" => Ok(Carver::Cave(CaveCarver {
                probability: probability(v)?,
                y: HeightProvider::parse(get(v, "y")?)?,
                count: IntProvider::parse_range(get(v, "count")?, 0, i32::MAX)?,
                thickness: {
                    let t = FloatProvider::parse(get(v, "thickness")?)?;
                    if t.min() < 0.0 {
                        return err("thickness: Value provider too low: 0.0");
                    }
                    t
                },
                weird_thickness_bias: opt_bool(v, "weird_thickness_bias", false)?,
                room_vertical_radius_multiplier: FloatProvider::parse(get(v, "room_vertical_radius_multiplier")?)?,
                horizontal_radius_multiplier: FloatProvider::parse(get(v, "horizontal_radius_multiplier")?)?,
                vertical_radius_multiplier: FloatProvider::parse(get(v, "vertical_radius_multiplier")?)?,
                start_vertical_radius_multiplier: match v.get("start_vertical_radius_multiplier") {
                    Some(x) => FloatProvider::parse(x)?,
                    None => FloatProvider::Constant(1.0),
                },
                floor_level: FloatProvider::parse_range(get(v, "floor_level")?, -1.0, 1.0)?,
            })),
            "minecraft:canyon" => {
                let shape = get(v, "shape")?;
                let width_smoothness = get_i32(shape, "width_smoothness")?;
                if width_smoothness < 1 {
                    return err("width_smoothness must be positive");
                }
                Ok(Carver::Canyon(CanyonCarver {
                    probability: probability(v)?,
                    y: HeightProvider::parse(get(v, "y")?)?,
                    vertical_rotation: FloatProvider::parse(get(v, "vertical_rotation")?)?,
                    distance_factor: FloatProvider::parse(get(shape, "distance_factor")?)?,
                    thickness: FloatProvider::parse(get(shape, "thickness")?)?,
                    width_smoothness,
                    horizontal_radius_factor: FloatProvider::parse(get(shape, "horizontal_radius_factor")?)?,
                    vertical_radius_default_factor: get_f32(shape, "vertical_radius_default_factor")?,
                    vertical_radius_center_factor: get_f32(shape, "vertical_radius_center_factor")?,
                    y_scale: FloatProvider::parse(get(shape, "y_scale")?)?,
                }))
            }
            other => err(format!("unknown carver type {other}")),
        }
    }

    /// Load `worldgen/carver/<id>` (or an inline definition).
    pub fn load(loader: &Loader, v: &Value) -> PResult<Carver> {
        match v {
            Value::String(id) => {
                let j = loader.read_json("worldgen/carver", id)?;
                Carver::parse(&j).map_err(|e| DfError(format!("carver {id}: {}", e.0)))
            }
            _ => Carver::parse(v),
        }
    }

    pub fn is_start_chunk(&self, r: &mut WorldgenRandom) -> bool {
        let p = match self {
            Carver::Cave(c) => c.probability,
            Carver::Canyon(c) => c.probability,
        };
        r.next_float() <= p
    }

    pub fn carve(&self, ctx: &GenContext, r: &mut WorldgenRandom, chunk: ChunkPos, source: ChunkPos, mask: &mut CarvingMask) {
        match self {
            Carver::Cave(c) => c.carve(ctx, r, chunk, source, mask),
            Carver::Canyon(c) => c.carve(ctx, r, chunk, source, mask),
        }
    }
}

const RANGE: i32 = 4;

/// vanilla: `WorldCarver.carveEllipsoid`.
#[allow(clippy::too_many_arguments)]
fn carve_ellipsoid(
    chunk: ChunkPos,
    x: f64,
    y: f64,
    z: f64,
    horizontal_radius: f64,
    vertical_radius: f64,
    mask: &mut CarvingMask,
    skip: &dyn Fn(f64, f64, f64, i32) -> bool,
) {
    let center_x = (chunk.x * 16 + 8) as f64;
    let center_z = (chunk.z * 16 + 8) as f64;
    let max_delta = 16.0 + horizontal_radius * 2.0;
    if (x - center_x).abs() > max_delta || (z - center_z).abs() > max_delta {
        return;
    }
    let chunk_min_x = chunk.x * 16;
    let chunk_min_z = chunk.z * 16;
    let min_xi = (mth::floor(x - horizontal_radius) - chunk_min_x - 1).max(0);
    let max_xi = (mth::floor(x + horizontal_radius) - chunk_min_x).min(15);
    let min_y = (mth::floor(y - vertical_radius) - 1).max(mask.min_y());
    let max_y = (mth::floor(y + vertical_radius) + 1).min(mask.max_y());
    let min_zi = (mth::floor(z - horizontal_radius) - chunk_min_z - 1).max(0);
    let max_zi = (mth::floor(z + horizontal_radius) - chunk_min_z).min(15);
    for xi in min_xi..=max_xi {
        let world_x = chunk_min_x + xi;
        let xd = (world_x as f64 + 0.5 - x) / horizontal_radius;
        for zi in min_zi..=max_zi {
            let world_z = chunk_min_z + zi;
            let zd = (world_z as f64 + 0.5 - z) / horizontal_radius;
            if xd * xd + zd * zd < 1.0 {
                let mut wy = max_y;
                while wy > min_y {
                    let yd = (wy as f64 - 0.5 - y) / vertical_radius;
                    if !skip(xd, yd, zd, wy) {
                        mask.carve(xi, wy, zi);
                    }
                    wy -= 1;
                }
            }
        }
    }
}

/// vanilla: `WorldCarver.canReach`.
fn can_reach(chunk: ChunkPos, x: f64, z: f64, current_step: i32, total_steps: i32, thickness: f32) -> bool {
    let xd = x - (chunk.x * 16 + 8) as f64;
    let zd = z - (chunk.z * 16 + 8) as f64;
    let remaining = (total_steps - current_step) as f64;
    let rr = (thickness + 2.0f32 + 16.0f32) as f64;
    xd * xd + zd * zd - remaining * remaining <= rr * rr
}

impl CaveCarver {
    fn carve(&self, ctx: &GenContext, r: &mut WorldgenRandom, chunk: ChunkPos, source: ChunkPos, mask: &mut CarvingMask) {
        let max_distance = (RANGE * 2 - 1) * 16;
        let cave_count = self.count.sample(r);
        for _ in 0..cave_count {
            let x = (source.x * 16 + r.next_int_bound(16)) as f64;
            let y = self.y.sample(r, ctx) as f64;
            let z = (source.z * 16 + r.next_int_bound(16)) as f64;
            let hrm = self.horizontal_radius_multiplier.sample(r) as f64;
            let vrm = self.vertical_radius_multiplier.sample(r) as f64;
            let svrm = self.start_vertical_radius_multiplier.sample(r) as f64;
            let floor_level = self.floor_level.sample(r) as f64;
            let skip = move |xd: f64, yd: f64, zd: f64, _y: i32| yd <= floor_level || xd * xd + yd * yd + zd * zd >= 1.0;
            let mut tunnels = 1;
            if r.next_int_bound(4) == 0 {
                let y_scale = self.room_vertical_radius_multiplier.sample(r) as f64;
                let thickness = 1.0f32 + r.next_float() * 6.0f32;
                // vanilla: createRoom
                let hr = 1.5 + (sin(1.5707963705062866) * thickness) as f64;
                let vr = hr * y_scale;
                carve_ellipsoid(chunk, x + 1.0, y, z, hr, vr, mask, &skip);
                tunnels = 1 + r.next_int_bound(4);
            }
            for _ in 0..tunnels {
                let horizontal_rotation = r.next_float() * 6.2831855f32;
                let vertical_rotation = (r.next_float() - 0.5f32) / 4.0f32;
                let thickness = self.thickness(r);
                let distance = max_distance - r.next_int_bound(max_distance / 4);
                let seed = r.next_long();
                create_tunnel(
                    chunk,
                    seed,
                    (x, y, z),
                    hrm,
                    vrm,
                    thickness,
                    horizontal_rotation,
                    vertical_rotation,
                    0,
                    distance,
                    svrm,
                    mask,
                    &skip,
                );
            }
        }
    }

    fn thickness(&self, r: &mut WorldgenRandom) -> f32 {
        let mut t = self.thickness.sample(r);
        if self.weird_thickness_bias && r.next_int_bound(10) == 0 {
            let a = r.next_float();
            let b = r.next_float();
            t *= a * b * 3.0f32 + 1.0f32;
        }
        t
    }
}

/// vanilla: `CaveWorldCarver.createTunnel`.
#[allow(clippy::too_many_arguments)]
fn create_tunnel(
    chunk: ChunkPos,
    tunnel_seed: i64,
    pos: (f64, f64, f64),
    hrm: f64,
    vrm: f64,
    thickness: f32,
    mut horizontal_rotation: f32,
    mut vertical_rotation: f32,
    step: i32,
    dist: i32,
    y_scale: f64,
    mask: &mut CarvingMask,
    skip: &dyn Fn(f64, f64, f64, i32) -> bool,
) {
    let (mut x, mut y, mut z) = pos;
    let mut r = LegacyRandom::new(tunnel_seed);
    let split_point = Rng::next_int_bound(&mut r, dist / 2) + dist / 4;
    let steep = Rng::next_int_bound(&mut r, 6) == 0;
    let mut y_rota = 0.0f32;
    let mut x_rota = 0.0f32;
    let mut current = step;
    while current < dist {
        let hr = 1.5 + (sin((std::f32::consts::PI * current as f32 / dist as f32) as f64) * thickness) as f64;
        let vr = hr * y_scale;
        let cos_x = cos(vertical_rotation as f64);
        x += (cos(horizontal_rotation as f64) * cos_x) as f64;
        y += sin(vertical_rotation as f64) as f64;
        z += (sin(horizontal_rotation as f64) * cos_x) as f64;
        vertical_rotation = vertical_rotation * if steep { 0.92f32 } else { 0.7f32 } + x_rota * 0.1f32;
        horizontal_rotation += y_rota * 0.1f32;
        let (a, b, c) = (r.next_float(), r.next_float(), r.next_float());
        x_rota = x_rota * 0.9f32 + (a - b) * c * 2.0f32;
        let (a, b, c) = (r.next_float(), r.next_float(), r.next_float());
        y_rota = y_rota * 0.75f32 + (a - b) * c * 4.0f32;
        if current == split_point && thickness > 1.0f32 {
            let s1 = r.next_long();
            let t1 = r.next_float() * 0.5f32 + 0.5f32;
            create_tunnel(
                chunk,
                s1,
                (x, y, z),
                hrm,
                vrm,
                t1,
                horizontal_rotation - 1.5707964f32,
                vertical_rotation / 3.0f32,
                current,
                dist,
                1.0,
                mask,
                skip,
            );
            let s2 = r.next_long();
            let t2 = r.next_float() * 0.5f32 + 0.5f32;
            create_tunnel(
                chunk,
                s2,
                (x, y, z),
                hrm,
                vrm,
                t2,
                horizontal_rotation + 1.5707964f32,
                vertical_rotation / 3.0f32,
                current,
                dist,
                1.0,
                mask,
                skip,
            );
            return;
        }
        if Rng::next_int_bound(&mut r, 4) != 0 {
            if !can_reach(chunk, x, z, current, dist, thickness) {
                return;
            }
            carve_ellipsoid(chunk, x, y, z, hr * hrm, vr * vrm, mask, skip);
        }
        current += 1;
    }
}

impl CanyonCarver {
    fn carve(&self, ctx: &GenContext, r: &mut WorldgenRandom, chunk: ChunkPos, source: ChunkPos, mask: &mut CarvingMask) {
        let max_distance = (RANGE * 2 - 1) * 16;
        let x = (source.x * 16 + r.next_int_bound(16)) as f64;
        let y = self.y.sample(r, ctx);
        let z = (source.z * 16 + r.next_int_bound(16)) as f64;
        let horizontal_rotation = r.next_float() * 6.2831855f32;
        let vertical_rotation = self.vertical_rotation.sample(r);
        let y_scale = self.y_scale.sample(r) as f64;
        let thickness = self.thickness.sample(r);
        let distance = (max_distance as f32 * self.distance_factor.sample(r)) as i32;
        let seed = r.next_long();
        self.do_carve(ctx, chunk, seed, (x, y as f64, z), thickness, horizontal_rotation, vertical_rotation, distance, y_scale, mask);
    }

    #[allow(clippy::too_many_arguments)]
    fn do_carve(
        &self,
        ctx: &GenContext,
        chunk: ChunkPos,
        seed: i64,
        pos: (f64, f64, f64),
        thickness: f32,
        mut horizontal_rotation: f32,
        mut vertical_rotation: f32,
        distance: i32,
        y_scale: f64,
        mask: &mut CarvingMask,
    ) {
        let (mut x, mut y, mut z) = pos;
        let mut r = LegacyRandom::new(seed);
        // vanilla: initWidthFactors
        let depth = ctx.height.max(0) as usize;
        let mut widths = vec![0f32; depth];
        let mut wf = 1.0f32;
        for (i, w) in widths.iter_mut().enumerate() {
            if i == 0 || Rng::next_int_bound(&mut r, self.width_smoothness) == 0 {
                let a = r.next_float();
                wf = 1.0f32 + a * r.next_float();
            }
            *w = wf * wf;
        }
        let min_gen_y = ctx.min_y;
        let skip = |xd: f64, yd: f64, zd: f64, wy: i32| -> bool {
            let yi = (wy - min_gen_y - 1) as usize;
            let w = widths.get(yi).copied().unwrap_or(1.0) as f64;
            (xd * xd + zd * zd) * w + yd * yd / 6.0 >= 1.0
        };
        let mut y_rota = 0.0f32;
        let mut x_rota = 0.0f32;
        for current in 0..distance {
            let hr = 1.5 + (sin((current as f32 * std::f32::consts::PI / distance as f32) as f64) * thickness) as f64;
            let vr = hr * y_scale;
            let hr2 = hr * self.horizontal_radius_factor.sample(&mut r) as f64;
            // vanilla: updateVerticalRadius(random, verticalRadius, (float) distance, (float) currentStep)
            let vm = 1.0f32 - (0.5f32 - current as f32 / distance as f32).abs() * 2.0f32;
            let factor = self.vertical_radius_default_factor + self.vertical_radius_center_factor * vm;
            let vr2 = factor as f64 * vr * random_between(&mut r, 0.75, 1.0) as f64;
            let xc = cos(vertical_rotation as f64);
            let xs = sin(vertical_rotation as f64);
            x += (cos(horizontal_rotation as f64) * xc) as f64;
            y += xs as f64;
            z += (sin(horizontal_rotation as f64) * xc) as f64;
            vertical_rotation = vertical_rotation * 0.7f32 + x_rota * 0.05f32;
            horizontal_rotation += y_rota * 0.05f32;
            let (a, b, c) = (r.next_float(), r.next_float(), r.next_float());
            x_rota = x_rota * 0.8f32 + (a - b) * c * 2.0f32;
            let (a, b, c) = (r.next_float(), r.next_float(), r.next_float());
            y_rota = y_rota * 0.5f32 + (a - b) * c * 4.0f32;
            if Rng::next_int_bound(&mut r, 4) != 0 {
                if !can_reach(chunk, x, z, current, distance, thickness) {
                    return;
                }
                carve_ellipsoid(chunk, x, y, z, hr2, vr2, mask, &skip);
            }
        }
    }
}

/// Parsed `carvers` HolderSet of a biome.
pub fn parse_carver_list(loader: &Loader, v: &Value) -> PResult<Vec<std::sync::Arc<Carver>>> {
    let mut out = Vec::new();
    for item in crate::holder::holder_set(loader, "worldgen/carver", v)? {
        out.push(std::sync::Arc::new(Carver::load(loader, &item)?));
    }
    Ok(out)
}

/// Blocks the carving-mask application looks at.
#[derive(Clone, Copy)]
pub struct CarveBlocks {
    pub grass_block: Block,
    pub mycelium: Block,
    pub dirt: Block,
}

impl CarveBlocks {
    pub fn get() -> CarveBlocks {
        let b = |n: &str| Block::from_name(n).unwrap_or_else(|| panic!("vanilla block {n} missing from mc-data"));
        CarveBlocks { grass_block: b("minecraft:grass_block"), mycelium: b("minecraft:mycelium"), dirt: b("minecraft:dirt") }
    }
}

/// True when a state carries a fluid (`!getFluidState().isEmpty()`).
#[inline]
pub fn has_fluid(s: BlockState) -> bool {
    crate::state::has_fluid(s)
}

/// Seed-independent carver data of a generator (per internal biome index).
pub struct CarverData {
    pub by_biome: Vec<Vec<std::sync::Arc<Carver>>>,
    pub uncarvable: crate::tags::BlockSet,
    pub blocks: CarveBlocks,
}

impl CarverData {
    /// Read the `carvers` of every biome known to the generator (`worldgen/biome/<name>`).
    pub fn load(loader: &Loader, biomes: &crate::biome::BiomeRegistry) -> PResult<CarverData> {
        let mut cache: std::collections::HashMap<String, std::sync::Arc<Carver>> = Default::default();
        let mut by_biome = Vec::with_capacity(biomes.len());
        for name in biomes.names() {
            let j = loader.read_json("worldgen/biome", name)?;
            let mut list = Vec::new();
            if let Some(c) = j.get("carvers") {
                for item in crate::holder::holder_set(loader, "worldgen/carver", c)? {
                    let carver = match &item {
                        Value::String(id) => match cache.get(id) {
                            Some(c) => c.clone(),
                            None => {
                                let c = std::sync::Arc::new(Carver::load(loader, &item)?);
                                cache.insert(id.clone(), c.clone());
                                c
                            }
                        },
                        _ => std::sync::Arc::new(Carver::parse(&item)?),
                    };
                    list.push(carver);
                }
            }
            by_biome.push(list);
        }
        Ok(CarverData { by_biome, uncarvable: crate::tags::BlockSet::load(loader, "minecraft:uncarvable")?, blocks: CarveBlocks::get() })
    }
}

/// vanilla: `NoiseBasedChunkGenerator.generateCarvers` + `applyCarvingMask`. `carver_biome` is the
/// biome of a source chunk at quart (minBlockX >> 2, 0, minBlockZ >> 2) from the uncached resolver.
pub fn generate_carvers(
    core: &crate::generator::GeneratorCore,
    chunk: &mut crate::proto::ProtoChunk,
    nc: &mut crate::terrain::NoiseChunk,
    carver_biome: &dyn Fn(ChunkPos) -> u16,
) {
    let data = &core.carvers;
    let ctx = core.gen_context();
    let pos = chunk.pos;
    // vanilla: protectedBlocksOnTop = chunk.isUpgrading() ? 0 : 7
    let max_y = ctx.min_y + ctx.height - 1 - 7;
    let mut mask = CarvingMask::new(ctx.min_y + 1, max_y);
    let mut random = WorldgenRandom::legacy(0);
    for dx in -8..=8 {
        for dz in -8..=8 {
            let source = ChunkPos::new(pos.x + dx, pos.z + dz);
            let biome = carver_biome(source);
            let carvers = match data.by_biome.get(biome as usize) {
                Some(c) => c,
                None => continue,
            };
            for (index, carver) in carvers.iter().enumerate() {
                random.set_large_feature_seed(core.seed.wrapping_add(index as i64), source.x, source.z);
                if carver.is_start_chunk(&mut random) {
                    carver.carve(&ctx, &mut random, pos, source, &mut mask);
                }
            }
        }
    }
    if mask.is_empty() {
        return;
    }
    apply_carving_mask(core, chunk, nc, &mask);
}

/// vanilla: `NoiseBasedChunkGenerator.applyCarvingMask` (empty blender: no carving filter).
fn apply_carving_mask(
    core: &crate::generator::GeneratorCore,
    chunk: &mut crate::proto::ProtoChunk,
    nc: &mut crate::terrain::NoiseChunk,
    mask: &CarvingMask,
) {
    let data = &core.carvers;
    let prog = &*core.state.program;
    let preds = &core.terrain.motion;
    let zoom_seed = core.material.zoom_seed();
    let quart = |qx: i32, qy: i32, qz: i32| core.biome_source.biome_at(&core.state, qx, qy, qz);
    let biome_at = |x: i32, y: i32, z: i32| crate::material::zoom_biome(zoom_seed, x, y, z, &quart);
    let (min_bx, min_bz) = (chunk.pos.x * 16, chunk.pos.z * 16);
    for (x, z, bottom, top) in mask.segments() {
        let mut has_grass = false;
        let (wx, wz) = (min_bx + x, min_bz + z);
        let mut wy = top;
        while wy >= bottom {
            let old = chunk.get(x, wy, z);
            if !data.uncarvable.contains(old.block()) {
                if old.block() == data.blocks.grass_block || old.block() == data.blocks.mycelium {
                    has_grass = true;
                }
                if let Some(state) = nc.aquifer.compute_substance(prog, &mut nc.ctx, wx, wy, wz, 0.0) {
                    chunk.set_block_state(x, wy, z, state, preds);
                    if nc.aquifer.should_schedule_fluid_update() && crate::state::has_fluid(state) {
                        chunk.mark_post_processing(x, wy, z);
                    }
                    if has_grass && chunk.get(x, wy - 1, z).block() == data.blocks.dirt {
                        let under_fluid = state.has_fluid();
                        if let Some(top_material) = core.material.top_material(core, chunk, nc, &biome_at, wx, wy - 1, wz, under_fluid) {
                            chunk.set_block_state(x, wy - 1, z, top_material, preds);
                            if top_material.has_fluid() {
                                chunk.mark_post_processing(x, wy - 1, z);
                            }
                        }
                    }
                }
            }
            wy -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_visit_matches_bitset_semantics() {
        let mut m = CarvingMask::new(-63, 312);
        m.carve(0, -63, 0);
        m.carve(0, 312, 15);
        m.carve(1, -63, 0);
        m.carve(3, 10, 4);
        m.carve(3, 11, 4);
        m.carve(3, 13, 4);
        let s = m.segments();
        // top of column (0,15) and bottom of column (1,0) are adjacent bits: one run, two columns.
        assert_eq!(s, vec![(0, 0, -63, -63), (0, 15, 312, 312), (1, 0, -63, -63), (3, 4, 10, 11), (3, 4, 13, 13)]);
        assert!(!m.is_empty());
        assert!(CarvingMask::new(-63, 312).is_empty());
    }

    #[test]
    fn sin_table_spot_values() {
        assert_eq!(sin(0.0), 0.0);
        assert_eq!(cos(0.0), 1.0);
        assert!((sin(std::f64::consts::FRAC_PI_2) - 1.0).abs() < 1e-6);
    }
}
