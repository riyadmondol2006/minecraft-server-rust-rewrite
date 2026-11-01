//! Weather and light queries blocks need: vanilla `Level.getBiome` (BiomeManager zoom),
//! `Biome.getPrecipitationAt/shouldFreeze/shouldSnow`, `Level.isRainingAt/precipitationAt`,
//! `ServerLevel.tickPrecipitation`, `getHeightmapPos(MOTION_BLOCKING)` and light levels.
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).
//!
//! Light: [`Ctx::sky_brightness`] / [`Ctx::block_brightness`] are the single entry points
//! block code uses for vanilla `getBrightness(LightLayer, pos)`; both read mc-light through
//! `Level` (agent D). Sky darkening is not implemented (see [`Ctx::sky_darken`]).

use std::sync::OnceLock;

use mc_data::BlockState;
use mc_protocol::types::BlockPos;
use mc_worldgen::biome::{BiomeClimate, TemperatureNoises};
use mc_world::{ChunkPos, HeightmapType};

use super::ids as B;
use super::props;
use crate::fluid::{FluidKind, fluid_state};
use crate::block::PosExt;
use crate::game::ctx::Ctx;

/// vanilla `Biome.Precipitation`
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Precipitation {
    None,
    Rain,
    Snow,
}

fn noises() -> &'static TemperatureNoises {
    static N: OnceLock<TemperatureNoises> = OnceLock::new();
    N.get_or_init(TemperatureNoises::new)
}

/// Climate of every biome (by the chunk biome id = synchronized registry order).
fn climates() -> &'static [BiomeClimate] {
    static C: OnceLock<Vec<BiomeClimate>> = OnceLock::new();
    C.get_or_init(|| {
        let Some(data) = crate::data::installed() else { return Vec::new() };
        data.biome_names
            .iter()
            .map(|name| {
                let j = data.registries.get_json("minecraft:worldgen/biome", name);
                let get = |k: &str| j.and_then(|j| j.get(k));
                BiomeClimate {
                    has_precipitation: get("has_precipitation").and_then(|v| v.as_bool()).unwrap_or(true),
                    temperature: get("temperature").and_then(|v| v.as_f64()).unwrap_or(0.8) as f32,
                    frozen: get("temperature_modifier").and_then(|v| v.as_str()) == Some("frozen"),
                }
            })
            .collect()
    })
}

fn climate(biome: u16) -> BiomeClimate {
    climates().get(biome as usize).copied().unwrap_or(BiomeClimate { has_precipitation: true, temperature: 0.8, frozen: false })
}

/// vanilla `BiomeManager.obfuscateSeed(seed)` (cached: SHA-256 per call would be wasteful).
fn zoom_seed(seed: i64) -> i64 {
    thread_local! {
        static S: std::cell::Cell<Option<(i64, i64)>> = const { std::cell::Cell::new(None) };
    }
    if let Some((k, v)) = S.with(|s| s.get())
        && k == seed
    {
        return v;
    }
    let v = crate::game::obfuscate_seed(seed);
    S.with(|s| s.set(Some((seed, v))));
    v
}

impl Ctx<'_> {
    /// vanilla `Level.getBiome(pos)` (`BiomeManager.getBiome`: fiddled zoom over the stored
    /// quart biomes). Quarts in unloaded chunks read from the nearest loaded quart of `pos`'s
    /// chunk (vanilla would load the chunk).
    pub fn biome_at(&self, pos: BlockPos) -> u16 {
        let home = ChunkPos::new(pos.x >> 4, pos.z >> 4);
        let quart = |qx: i32, qy: i32, qz: i32| -> u16 {
            let cp = ChunkPos::new(qx >> 2, qz >> 2);
            if let Some(c) = self.level.chunks.get(&cp) {
                return c.data.chunk.get_biome((qx & 3) as u32, qy, (qz & 3) as u32);
            }
            match self.level.chunks.get(&home) {
                Some(c) => {
                    let lx = (qx - home.x * 4).clamp(0, 3) as u32;
                    let lz = (qz - home.z * 4).clamp(0, 3) as u32;
                    c.data.chunk.get_biome(lx, qy, lz)
                }
                None => 0,
            }
        };
        mc_worldgen::material::zoom_biome(zoom_seed(self.world.seed), pos.x, pos.y, pos.z, &quart)
    }

    /// vanilla `Biome.getPrecipitationAt(pos, seaLevel)` of `biome`.
    pub fn biome_precipitation_at(&self, biome: u16, pos: BlockPos) -> Precipitation {
        let c = climate(biome);
        if !c.has_precipitation {
            return Precipitation::None;
        }
        if noises().cold_enough_to_snow(c, pos.x, pos.y, pos.z, self.level.sea_level) { Precipitation::Snow } else { Precipitation::Rain }
    }
    /// vanilla `Biome.warmEnoughToRain(pos, seaLevel)` (temperature ≥ 0.15) at `pos`'s biome.
    pub fn warm_enough_to_rain(&self, biome: u16, pos: BlockPos) -> bool {
        !noises().cold_enough_to_snow(climate(biome), pos.x, pos.y, pos.z, self.level.sea_level)
    }

    /// vanilla `getHeightmapPos(MOTION_BLOCKING, pos).getY()` (first free y above the column).
    pub fn motion_blocking_height(&self, x: i32, z: i32) -> i32 {
        self.heightmap_height(HeightmapType::MotionBlocking, x, z)
    }
    /// vanilla `Level.getHeight(type, x, z)` for the heightmaps mcrs maintains.
    pub fn heightmap_height(&self, t: HeightmapType, x: i32, z: i32) -> i32 {
        let min = self.level.dim.min_y;
        match self.level.chunks.get(&ChunkPos::new(x >> 4, z >> 4)).and_then(|c| c.data.chunk.heightmap(t)) {
            Some(h) => min + h.get_relative((x & 15) as usize, (z & 15) as usize) as i32,
            None => min,
        }
    }

    /// vanilla `Level.precipitationAt(pos)`
    pub fn precipitation_at(&self, pos: BlockPos) -> Precipitation {
        if !self.level.is_raining() || !self.can_see_sky(pos) || self.motion_blocking_height(pos.x, pos.z) > pos.y {
            return Precipitation::None;
        }
        self.biome_precipitation_at(self.biome_at(pos), pos)
    }
    /// vanilla `Level.isRainingAt(pos)`
    pub fn is_raining_at(&self, pos: BlockPos) -> bool {
        self.precipitation_at(pos) == Precipitation::Rain
    }

    /// vanilla `canSeeSky(pos)` (sky brightness 15).
    pub fn can_see_sky(&self, pos: BlockPos) -> bool {
        self.sky_brightness(pos) >= 15
    }
    /// vanilla `getBrightness(LightLayer.SKY, pos)` (mc-light through `Level`; 0 without sky).
    pub fn sky_brightness(&self, pos: BlockPos) -> i32 {
        self.level.approx_sky_light(pos)
    }
    /// vanilla `getBrightness(LightLayer.BLOCK, pos)` (mc-light through `Level`).
    pub fn block_brightness(&self, pos: BlockPos) -> i32 {
        self.level.brightness(mc_light::LightLayer::Block, pos)
    }
    /// vanilla `getRawBrightness(pos, skyDarken)` = max(sky − skyDarken, block).
    pub fn raw_brightness(&self, pos: BlockPos, sky_darken: i32) -> i32 {
        (self.sky_brightness(pos) - sky_darken).max(self.block_brightness(pos))
    }
    /// vanilla `Level.getSkyDarken()` = 15 − the dimension's `minecraft:gameplay/sky_light_level`
    /// environment attribute (26.x timelines). **Not implemented**: the timeline / environment
    /// attribute system does not exist in mcrs yet, so this is 0 (full daylight) and logged once.
    pub fn sky_darken(&self) -> i32 {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!("unimplemented: environment attribute minecraft:gameplay/sky_light_level (timelines); sky darkening is 0"));
        0
    }
    /// vanilla `Level.getMaxLocalRawBrightness(pos)` (with the current sky darkening).
    pub fn max_local_raw_brightness(&self, pos: BlockPos) -> i32 {
        self.raw_brightness(pos, self.sky_darken())
    }
    /// vanilla `Level.isInsideBuildHeight(y)`
    pub fn inside_build_height(&self, y: i32) -> bool {
        let min = self.level.dim.min_y;
        y >= min && y < min + self.level.dim.height as i32
    }

    /// vanilla `Biome.shouldFreeze(level, pos, checkNeighbors)`
    pub fn should_freeze(&self, biome: u16, pos: BlockPos, check_neighbors: bool) -> bool {
        if self.warm_enough_to_rain(biome, pos) || !self.inside_build_height(pos.y) || self.block_brightness(pos) >= 10 {
            return false;
        }
        let state = self.block_state(pos);
        let f = fluid_state(state);
        if f.kind == FluidKind::Water && super::registry::is_instance(state.block(), "LiquidBlock") {
            if !check_neighbors {
                return true;
            }
            let water = |p: BlockPos| self.fluid_state(p).is_water();
            let surrounded = water(pos.west()) && water(pos.east()) && water(pos.north()) && water(pos.south());
            return !surrounded;
        }
        false
    }

    /// vanilla `Biome.shouldSnow(level, pos)`
    pub fn should_snow(&self, biome: u16, pos: BlockPos) -> bool {
        if self.biome_precipitation_at(biome, pos) != Precipitation::Snow || !self.inside_build_height(pos.y) || self.block_brightness(pos) >= 10 {
            return false;
        }
        let state = self.block_state(pos);
        (state.is_air() || state.block() == B::SNOW) && super::behaviour(B::SNOW).can_survive(B::SNOW.default_state(), self, pos)
    }
}

/// vanilla `ServerLevel.tickPrecipitation(pos)`: ice on freezing water, snow layers, and
/// `Block.handlePrecipitation` (cauldrons) under rain/snow.
pub fn tick_precipitation(ctx: &mut Ctx, pos: BlockPos) {
    let top_y = ctx.motion_blocking_height(pos.x, pos.z);
    let top = BlockPos::new(pos.x, top_y, pos.z);
    let below = top.below();
    let biome = ctx.biome_at(top);
    if ctx.should_freeze(biome, below, true) {
        ctx.set_block_and_update(below, B::ICE.default_state());
    }
    if ctx.level.is_raining() {
        let max_height = ctx.rule_int("minecraft:max_snow_accumulation_height");
        if max_height > 0 && ctx.should_snow(biome, top) {
            let state = ctx.block_state(top);
            if state.block() == B::SNOW {
                let layers = props::LAYERS.int(state);
                if layers < max_height.min(8) {
                    let new = props::LAYERS.with_int(state, layers + 1);
                    // vanilla Block.pushEntitiesUp (entity movement is agent A's)
                    ctx.set_block_and_update(top, new);
                }
            } else {
                ctx.set_block_and_update(top, B::SNOW.default_state());
            }
        }
        let p = ctx.biome_precipitation_at(biome, below);
        if p != Precipitation::None {
            let bs = ctx.block_state(below);
            super::behaviours::cauldron::handle_precipitation(ctx, bs, below, p);
        }
    }
}

/// State helper: `state.is(Blocks.SNOW)`.
pub fn is_snow_layer(s: BlockState) -> bool {
    s.block() == B::SNOW
}
