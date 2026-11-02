//! vanilla features: `vegetation_patch`, `waterlogged_vegetation_patch`, `disk`, `block_column`,
//! `multiface_growth` (+ `MultifaceSpreader`), `random_neighbor_spread`,
//! `projected_random_patchy_square`, `single_block_pillar`.

use std::sync::Arc;

use mc_data::{Block, BlockState};
use serde_json::Value;

use super::blocks::{self, Dir, Support, T, blk};
use super::jcoll::JavaPosSet;
use super::predicate::{BlockList, BlockPredicate};
use super::provider::Provider;
use super::survive::can_attach_to;
use super::{FeatureImpl, FeatureLoader, PlacedFeature};
use crate::density::DfError;
use crate::density::parse::{PResult, int_value};
use crate::random::Rng;
use crate::region::{UPDATE_CLIENTS, WorldGenRegion};
use crate::valueprov::{IntProvider, get, get_f32, opt_bool, opt_i32};

fn err<T>(m: impl Into<String>) -> PResult<T> {
    Err(DfError(m.into()))
}

fn dir_of(v: &Value) -> PResult<Dir> {
    v.as_str().and_then(Dir::from_name).ok_or_else(|| DfError("bad direction".into()))
}

fn chance(v: &Value, key: &str) -> PResult<f32> {
    let c = get_f32(v, key)?;
    if !(0.0..=1.0).contains(&c) {
        return err(format!("{key} out of range [0, 1]"));
    }
    Ok(c)
}

/// vanilla `Feature.markAboveForPostProcessing`.
pub fn mark_above_for_post_processing(r: &mut WorldGenRegion, x: i32, y: i32, z: i32) {
    for i in 1..=2 {
        if r.block(x, y + i, z).is_air() {
            return;
        }
        r.mark_post_processing(x, y + i, z);
    }
}

/// vanilla `Util.shuffle` (in place, Fisher-Yates from the end).
pub fn shuffle<T>(list: &mut [T], rnd: &mut dyn Rng) {
    let mut i = list.len();
    while i > 1 {
        let swap_to = rnd.next_int_bound(i as i32) as usize;
        list.swap(i - 1, swap_to);
        i -= 1;
    }
}

// ---------------------------------------------------------------- vegetation patch

pub struct VegetationPatch {
    replaceable: BlockList,
    ground_state: Arc<Provider>,
    vegetation: Arc<PlacedFeature>,
    /// Cave surface direction (floor = down, ceiling = up).
    surface: Dir,
    depth: IntProvider,
    extra_bottom_block_chance: f32,
    vertical_range: i32,
    vegetation_chance: f32,
    xz_radius: IntProvider,
    extra_edge_column_chance: f32,
    waterlogged: bool,
}

impl VegetationPatch {
    pub fn parse(l: &FeatureLoader, v: &Value, waterlogged: bool) -> PResult<Self> {
        let surface = match get(v, "surface")?.as_str() {
            Some("floor") => Dir::Down,
            Some("ceiling") => Dir::Up,
            _ => return err("surface must be floor or ceiling"),
        };
        let vertical_range = int_value(get(v, "vertical_range")?)?;
        if !(1..=256).contains(&vertical_range) {
            return err("vertical_range out of range");
        }
        Ok(VegetationPatch {
            replaceable: l.block_list(get(v, "replaceable")?)?,
            ground_state: l.provider(get(v, "ground_state")?)?,
            vegetation: l.placed_feature(get(v, "vegetation_feature")?)?,
            surface,
            depth: IntProvider::parse_range(get(v, "depth")?, 1, 128)?,
            extra_bottom_block_chance: chance(v, "extra_bottom_block_chance")?,
            vertical_range,
            vegetation_chance: chance(v, "vegetation_chance")?,
            xz_radius: IntProvider::parse(get(v, "xz_radius")?)?,
            extra_edge_column_chance: chance(v, "extra_edge_column_chance")?,
            waterlogged,
        })
    }

    fn place_ground_patch(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32), xr: i32, zr: i32) -> JavaPosSet {
        let inwards = self.surface;
        let outwards = inwards.opposite();
        let (iy, oy) = (inwards.step().1, outwards.step().1);
        let mut surface = JavaPosSet::new();
        for dx in -xr..=xr {
            let x_edge = dx == -xr || dx == xr;
            for dz in -zr..=zr {
                let z_edge = dz == -zr || dz == zr;
                let edge = x_edge || z_edge;
                let corner = x_edge && z_edge;
                let edge_not_corner = edge && !corner;
                if corner {
                    continue;
                }
                if edge_not_corner && !(self.extra_edge_column_chance != 0.0 && rnd.next_float() <= self.extra_edge_column_chance) {
                    continue;
                }
                let (px, pz) = (o.0 + dx, o.2 + dz);
                let mut py = o.1;
                let mut off = 0;
                while r.block(px, py, pz).is_air() && off < self.vertical_range {
                    py += iy;
                    off += 1;
                }
                let mut off = 0;
                while !r.block(px, py, pz).is_air() && off < self.vertical_range {
                    py += oy;
                    off += 1;
                }
                let by = py + iy;
                let below = r.block(px, by, pz);
                if r.is_empty_block(px, py, pz) && blocks::is_face_sturdy(below, outwards, Support::Full) {
                    let depth = self.depth.sample(rnd)
                        + if self.extra_bottom_block_chance > 0.0 && rnd.next_float() < self.extra_bottom_block_chance { 1 } else { 0 };
                    if self.place_ground(r, rnd, (px, by, pz), depth) {
                        surface.insert((px, by, pz));
                    }
                }
            }
        }
        if !self.waterlogged {
            return surface;
        }
        // WaterloggedVegetationPatchFeature.placeGroundPatch
        let mut water = JavaPosSet::new();
        for p in surface.iter() {
            let exposed = [Dir::North, Dir::East, Dir::South, Dir::West, Dir::Down].iter().any(|d| {
                let (dx, dy, dz) = d.step();
                !blocks::is_face_sturdy(r.block(p.0 + dx, p.1 + dy, p.2 + dz), d.opposite(), Support::Full)
            });
            if !exposed {
                water.insert(p);
            }
        }
        let w = blk().water.default_state();
        for p in water.iter() {
            r.set_block(p.0, p.1, p.2, w, UPDATE_CLIENTS);
        }
        water
    }

    fn place_ground(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, start: (i32, i32, i32), depth: i32) -> bool {
        let (x, mut y, z) = start;
        let step = self.surface.step().1;
        for i in 0..depth {
            let s = self.ground_state.get_state(r, rnd, x, y, z);
            let below = r.block(x, y, z);
            if s.block() != below.block() {
                if !self.replaceable.contains(below.block()) {
                    return i != 0;
                }
                r.set_block(x, y, z, s, UPDATE_CLIENTS);
                y += step;
            }
        }
        true
    }
}

impl FeatureImpl for VegetationPatch {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        let xr = self.xz_radius.sample(rnd) + 1;
        let zr = self.xz_radius.sample(rnd) + 1;
        let surface = self.place_ground_patch(r, rnd, o, xr, zr);
        let up = self.surface.opposite().step().1;
        for p in surface.iter() {
            if self.vegetation_chance > 0.0 && rnd.next_float() < self.vegetation_chance {
                if self.waterlogged {
                    // WaterloggedVegetationPatchFeature.placeVegetation(placementPos = surfacePos)
                    if self.vegetation.place(r, rnd, (p.0, p.1 - 1 + up, p.2)) {
                        let placed = r.block(p.0, p.1, p.2);
                        if placed.get("waterlogged") == Some("false") {
                            r.set_block(p.0, p.1, p.2, blocks::set_bool(placed, "waterlogged", true), UPDATE_CLIENTS);
                        }
                    }
                } else {
                    self.vegetation.place(r, rnd, (p.0, p.1 + up, p.2));
                }
            }
        }
        !surface.is_empty()
    }
}

// ---------------------------------------------------------------- disk

pub struct Disk {
    state: Arc<Provider>,
    target: BlockPredicate,
    radius: IntProvider,
    half_height: i32,
}

impl Disk {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        let half_height = int_value(get(v, "half_height")?)?;
        if !(0..=4).contains(&half_height) {
            return err("half_height out of range");
        }
        Ok(Disk {
            state: l.provider(get(v, "state_provider")?)?,
            target: BlockPredicate::parse(l, get(v, "target")?)?,
            radius: IntProvider::parse_range(get(v, "radius")?, 0, 8)?,
            half_height,
        })
    }
}

impl FeatureImpl for Disk {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        let mut any = false;
        let top = o.1 + self.half_height;
        let bottom = o.1 - self.half_height - 1;
        let rad = self.radius.sample(rnd);
        // BlockPos.betweenClosed: x fastest, then y, then z.
        for z in o.2 - rad..=o.2 + rad {
            for x in o.0 - rad..=o.0 + rad {
                let (xd, zd) = (x - o.0, z - o.2);
                if xd * xd + zd * zd > rad * rad {
                    continue;
                }
                let mut placed_above = false;
                let mut y = top;
                while y > bottom {
                    if self.target.test(r, x, y, z) {
                        if let Some(s) = self.state.get_optional_state(r, rnd, x, y, z) {
                            r.set_block(x, y, z, s, UPDATE_CLIENTS);
                            if !placed_above {
                                mark_above_for_post_processing(r, x, y, z);
                            }
                            any = true;
                            placed_above = true;
                        }
                    } else {
                        placed_above = false;
                    }
                    y -= 1;
                }
            }
        }
        any
    }
}

// ---------------------------------------------------------------- block column

pub struct BlockColumn {
    layers: Vec<(IntProvider, Arc<Provider>)>,
    direction: Dir,
    allowed: BlockPredicate,
    prioritize_tip: bool,
}

impl BlockColumn {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        let a = get(v, "layers")?.as_array().ok_or_else(|| DfError("layers must be a list".into()))?;
        let mut layers = Vec::with_capacity(a.len());
        for e in a {
            layers.push((IntProvider::parse_range(get(e, "height")?, 0, i32::MAX)?, l.provider(get(e, "provider")?)?));
        }
        Ok(BlockColumn {
            layers,
            direction: dir_of(get(v, "direction")?)?,
            allowed: BlockPredicate::parse(l, get(v, "allowed_placement")?)?,
            prioritize_tip: opt_bool(v, "prioritize_tip", false)?,
        })
    }
}

impl FeatureImpl for BlockColumn {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        let n = self.layers.len();
        let mut heights = vec![0i32; n];
        let mut total = 0i32;
        for (i, (h, _)) in self.layers.iter().enumerate() {
            heights[i] = h.sample(rnd);
            total = total.wrapping_add(heights[i]);
        }
        if total == 0 {
            return false;
        }
        let (dx, dy, dz) = self.direction.step();
        let (mut nx, mut ny, mut nz) = (o.0 + dx, o.1 + dy, o.2 + dz);
        for y in 0..total {
            if !self.allowed.test(r, nx, ny, nz) {
                // truncate
                let mut remove = total - y;
                let idx: Vec<usize> = if self.prioritize_tip { (0..n).collect() } else { (0..n).rev().collect() };
                for i in idx {
                    if remove <= 0 {
                        break;
                    }
                    let t = heights[i].min(remove);
                    remove -= t;
                    heights[i] -= t;
                }
                break;
            }
            nx += dx;
            ny += dy;
            nz += dz;
        }
        let (mut px, mut py, mut pz) = o;
        for (i, (_, p)) in self.layers.iter().enumerate() {
            for _ in 0..heights[i] {
                let s = p.get_state(r, rnd, px, py, pz);
                r.set_block(px, py, pz, s, UPDATE_CLIENTS);
                px += dx;
                py += dy;
                pz += dz;
            }
        }
        true
    }
}

// ---------------------------------------------------------------- multiface growth

/// Which `MultifaceSpreader` configuration a multiface block uses.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SpreaderKind {
    /// `DefaultSpreaderConfig` (glow lichen, other multiface blocks).
    Default,
    /// `SculkVeinBlock.SculkVeinSpreaderConfig(DEFAULT_SPREAD_ORDER)`.
    SculkVein,
}

/// vanilla `MultifaceBlock.isValidStateForPlacement`.
fn multiface_valid_for_placement(r: &WorldGenRegion, block: Block, old: BlockState, x: i32, y: i32, z: i32, d: Dir) -> bool {
    if old.block() == block && old.get(d.name()) == Some("true") {
        return false;
    }
    let (dx, dy, dz) = d.step();
    can_attach_to(r.block(x + dx, y + dy, z + dz), d)
}

/// vanilla `MultifaceBlock.getStateForPlacement(oldState, level, pos, direction)`.
pub fn multiface_state_for_placement(
    r: &WorldGenRegion,
    block: Block,
    old: BlockState,
    x: i32,
    y: i32,
    z: i32,
    d: Dir,
) -> Option<BlockState> {
    if !multiface_valid_for_placement(r, block, old, x, y, z, d) {
        return None;
    }
    let s = if old.block() == block {
        old
    } else if blocks::fluid_kind(old) == blocks::FluidKind::Water && blocks::fluid_is_source(old) {
        blocks::set_bool(default_multiface(block), "waterlogged", true)
    } else {
        default_multiface(block)
    };
    Some(blocks::set_bool(s, d.name(), true))
}

/// vanilla `MultifaceBlock.getDefaultMultifaceState` (all faces false, not waterlogged).
pub fn default_multiface(block: Block) -> BlockState {
    let mut s = blocks::set_bool(block.default_state(), "waterlogged", false);
    for d in Dir::ALL {
        s = blocks::set_bool(s, d.name(), false);
    }
    s
}

fn spreader_kind(block: Block) -> SpreaderKind {
    if block == blk().sculk_vein { SpreaderKind::SculkVein } else { SpreaderKind::Default }
}

/// `DefaultSpreaderConfig.stateCanBeReplaced` / sculk vein override.
fn state_can_be_replaced(
    r: &WorldGenRegion,
    kind: SpreaderKind,
    block: Block,
    source: (i32, i32, i32),
    p: (i32, i32, i32),
    face: Dir,
    existing: BlockState,
) -> bool {
    let b = blk();
    let default = |existing: BlockState| -> bool {
        existing.is_air() || existing.block() == block || (existing.block() == b.water && blocks::fluid_is_source(existing))
    };
    match kind {
        SpreaderKind::Default => default(existing),
        SpreaderKind::SculkVein => {
            let (fx, fy, fz) = face.step();
            let against = r.block(p.0 + fx, p.1 + fy, p.2 + fz);
            if against.block() == b.sculk
                || against.block() == b.sculk_catalyst
                || against.block() == Block::from_name("minecraft:moving_piston").unwrap_or(b.air)
            {
                return false;
            }
            let manhattan = (source.0 - p.0).abs() + (source.1 - p.1).abs() + (source.2 - p.2).abs();
            if manhattan == 2 {
                let (ox, oy, oz) = face.opposite().step();
                if blocks::is_face_sturdy(r.block(source.0 + ox, source.1 + oy, source.2 + oz), face, Support::Full) {
                    return false;
                }
            }
            let fk = blocks::fluid_kind(existing);
            let fluid_empty = existing.fluid().is_empty();
            if !fluid_empty && fk != blocks::FluidKind::Water {
                return false;
            }
            if r.tags().is(existing, T::Fire) {
                return false;
            }
            blocks::can_be_replaced(existing) || default(existing)
        }
    }
}

/// vanilla `MultifaceSpreader.SpreadType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpreadType {
    SamePosition,
    SamePlane,
    WrapAround,
}

/// `MultifaceSpreader.DEFAULT_SPREAD_ORDER`.
pub const DEFAULT_SPREAD_ORDER: [SpreadType; 3] = [SpreadType::SamePosition, SpreadType::SamePlane, SpreadType::WrapAround];

impl SpreadType {
    fn spread_pos(self, pos: (i32, i32, i32), spread: Dir, face: Dir) -> ((i32, i32, i32), Dir) {
        let (sx, sy, sz) = spread.step();
        let (fx, fy, fz) = face.step();
        match self {
            SpreadType::SamePosition => (pos, spread),
            SpreadType::SamePlane => ((pos.0 + sx, pos.1 + sy, pos.2 + sz), face),
            SpreadType::WrapAround => ((pos.0 + sx + fx, pos.1 + sy + fy, pos.2 + sz + fz), spread.opposite()),
        }
    }
}

/// `SpreadConfig.canSpreadFrom` (sculk veins accept any non-vein source block).
pub fn can_spread_from(block: Block, state: BlockState, face: Dir) -> bool {
    (spreader_kind(block) == SpreaderKind::SculkVein && state.block() != blk().sculk_vein) || state.get(face.name()) == Some("true")
}

/// `MultifaceSpreader.spreadFromFaceTowardDirection(state, level, pos, fromFace, spreadDirection, postProcess)`
/// for the spreader of `block` with the given spread types.
#[allow(clippy::too_many_arguments)]
pub fn spread_from_face_toward_direction(
    r: &mut WorldGenRegion,
    block: Block,
    types: &[SpreadType],
    state: BlockState,
    pos: (i32, i32, i32),
    face: Dir,
    spread: Dir,
    post_process: bool,
) -> bool {
    if spread.axis() == face.axis() {
        return false;
    }
    let kind = spreader_kind(block);
    let other_valid = kind == SpreaderKind::SculkVein && state.block() != blk().sculk_vein;
    if !(other_valid || (state.get(face.name()) == Some("true") && state.get(spread.name()) != Some("true"))) {
        return false;
    }
    let mut found = None;
    for t in types {
        let (p, f) = t.spread_pos(pos, spread, face);
        let existing = r.block(p.0, p.1, p.2);
        if state_can_be_replaced(r, kind, block, pos, p, f, existing) && multiface_valid_for_placement(r, block, existing, p.0, p.1, p.2, f)
        {
            found = Some((p, f));
            break;
        }
    }
    let Some((p, f)) = found else { return false };
    let old = r.block(p.0, p.1, p.2);
    match multiface_state_for_placement(r, block, old, p.0, p.1, p.2, f) {
        Some(ns) => {
            if post_process {
                r.mark_post_processing(p.0, p.1, p.2);
            }
            r.set_block(p.0, p.1, p.2, ns, UPDATE_CLIENTS)
        }
        None => false,
    }
}

/// `MultifaceSpreader.spreadAll(state, level, pos, postProcess)`: number of successful spreads.
pub fn spread_all(
    r: &mut WorldGenRegion,
    block: Block,
    types: &[SpreadType],
    state: BlockState,
    pos: (i32, i32, i32),
    post_process: bool,
) -> i64 {
    let mut n = 0;
    for face in Dir::ALL {
        if !can_spread_from(block, state, face) {
            continue;
        }
        for spread in Dir::ALL {
            if spread_from_face_toward_direction(r, block, types, state, pos, face, spread, post_process) {
                n += 1;
            }
        }
    }
    n
}

/// `MultifaceSpreader.spreadFromFaceTowardRandomDirection(state, level, pos, face, random, postProcess)`.
pub fn spread_from_face_toward_random_direction(
    r: &mut WorldGenRegion,
    block: Block,
    state: BlockState,
    pos: (i32, i32, i32),
    face: Dir,
    rnd: &mut dyn Rng,
    post_process: bool,
) -> bool {
    let mut dirs = Dir::ALL;
    shuffle(&mut dirs, rnd);
    for spread in dirs {
        if spread_from_face_toward_direction(r, block, &DEFAULT_SPREAD_ORDER, state, pos, face, spread, post_process) {
            return true;
        }
    }
    false
}

pub struct MultifaceGrowth {
    block: Block,
    search_range: i32,
    floor: bool,
    ceiling: bool,
    wall: bool,
    chance_of_spreading: f32,
    can_be_placed_on: BlockList,
}

impl MultifaceGrowth {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        let block = l.block(get(v, "block")?)?;
        let search_range = opt_i32(v, "search_range", 10)?;
        if !(1..=64).contains(&search_range) {
            return err("search_range out of range");
        }
        let chance = match v.get("chance_of_spreading") {
            Some(c) => crate::density::parse::float_value(c)?,
            None => 0.5,
        };
        Ok(MultifaceGrowth {
            block,
            search_range,
            floor: opt_bool(v, "can_place_on_floor", false)?,
            ceiling: opt_bool(v, "can_place_on_ceiling", false)?,
            wall: opt_bool(v, "can_place_on_wall", false)?,
            chance_of_spreading: chance,
            can_be_placed_on: l.block_list(get(v, "can_be_placed_on")?)?,
        })
    }

    fn valid_directions(&self) -> Vec<Dir> {
        let mut v = Vec::with_capacity(6);
        if self.ceiling {
            v.push(Dir::Up);
        }
        if self.floor {
            v.push(Dir::Down);
        }
        if self.wall {
            v.extend_from_slice(&Dir::HORIZONTAL);
        }
        v
    }

    fn place_growth_if_possible(
        &self,
        r: &mut WorldGenRegion,
        p: (i32, i32, i32),
        old: BlockState,
        rnd: &mut dyn Rng,
        dirs: &[Dir],
    ) -> bool {
        for &d in dirs {
            let (dx, dy, dz) = d.step();
            let n = r.block(p.0 + dx, p.1 + dy, p.2 + dz);
            if self.can_be_placed_on.contains(n.block()) {
                let Some(ns) = multiface_state_for_placement(r, self.block, old, p.0, p.1, p.2, d) else { return false };
                r.set_block(p.0, p.1, p.2, ns, 3);
                r.mark_post_processing(p.0, p.1, p.2);
                if rnd.next_float() < self.chance_of_spreading {
                    spread_from_face_toward_random_direction(r, self.block, ns, p, d, rnd, true);
                }
                return true;
            }
        }
        false
    }
}

fn air_or_water(s: BlockState) -> bool {
    s.is_air() || s.block() == blk().water
}

impl FeatureImpl for MultifaceGrowth {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        if !air_or_water(r.block(o.0, o.1, o.2)) {
            return false;
        }
        let mut dirs = self.valid_directions();
        shuffle(&mut dirs, rnd);
        let old = r.block(o.0, o.1, o.2);
        if self.place_growth_if_possible(r, o, old, rnd, &dirs) {
            return true;
        }
        for &sd in &dirs {
            let mut placement: Vec<Dir> = self.valid_directions().into_iter().filter(|d| *d != sd.opposite()).collect();
            shuffle(&mut placement, rnd);
            let (dx, dy, dz) = sd.step();
            for _ in 0..self.search_range {
                // vanilla quirk: pos.setWithOffset(origin, searchDirection) — always one step from origin.
                let p = (o.0 + dx, o.1 + dy, o.2 + dz);
                let s = r.block(p.0, p.1, p.2);
                if !air_or_water(s) && s.block() != self.block {
                    break;
                }
                if self.place_growth_if_possible(r, p, s, rnd, &placement) {
                    return true;
                }
            }
        }
        false
    }
}

// ---------------------------------------------------------------- random neighbor spread

pub struct RandomNeighborSpread {
    block: Arc<Provider>,
    accepted: BlockList,
    can_replace: BlockPredicate,
    attempts: IntProvider,
    xz: IntProvider,
    y: IntProvider,
}

impl RandomNeighborSpread {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        Ok(RandomNeighborSpread {
            block: l.provider(get(v, "block")?)?,
            accepted: l.block_list(get(v, "accepted_neighbors")?)?,
            can_replace: BlockPredicate::parse(l, get(v, "can_replace")?)?,
            attempts: IntProvider::parse_range(get(v, "attempts")?, 1, 3000)?,
            xz: IntProvider::parse_range(get(v, "xz_offset")?, -16, 16)?,
            y: IntProvider::parse_range(get(v, "y_offset")?, -16, 16)?,
        })
    }
}

impl FeatureImpl for RandomNeighborSpread {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        let s = self.block.get_state(r, rnd, o.0, o.1, o.2);
        r.set_block(o.0, o.1, o.2, s, UPDATE_CLIENTS);
        let attempts = self.attempts.sample(rnd);
        for _ in 0..attempts {
            let dx = self.xz.sample(rnd);
            let dy = self.y.sample(rnd);
            let dz = self.xz.sample(rnd);
            let p = (o.0 + dx, o.1 + dy, o.2 + dz);
            if self.can_replace.test(r, p.0, p.1, p.2) {
                let mut n = 0;
                for d in Dir::ALL {
                    let (ex, ey, ez) = d.step();
                    if self.accepted.contains(r.block(p.0 + ex, p.1 + ey, p.2 + ez).block()) {
                        n += 1;
                    }
                    if n > 1 {
                        break;
                    }
                }
                if n == 1 {
                    let s = self.block.get_state(r, rnd, p.0, p.1, p.2);
                    r.set_block(p.0, p.1, p.2, s, UPDATE_CLIENTS);
                }
            }
        }
        true
    }
}

// ---------------------------------------------------------------- projected random patchy square

pub struct ProjectedPatchySquare {
    block: Arc<Provider>,
    project_through: BlockPredicate,
    size: IntProvider,
    max_projection_height: i32,
}

impl ProjectedPatchySquare {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        let m = int_value(get(v, "max_projection_height")?)?;
        if m < 0 {
            return err("max_projection_height must be non-negative");
        }
        Ok(ProjectedPatchySquare {
            block: l.provider(get(v, "block")?)?,
            project_through: BlockPredicate::parse(l, get(v, "project_through")?)?,
            size: IntProvider::parse_range(get(v, "size")?, 1, 16)?,
            max_projection_height: m,
        })
    }
}

impl FeatureImpl for ProjectedPatchySquare {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        let size = self.size.sample(rnd);
        let bound = size * size + 1;
        for dx in -size..=size {
            for dz in -size..=size {
                let prob = dx.abs() * dz.abs();
                if rnd.next_int_bound(bound) < bound - prob {
                    let (bx, mut by, bz) = (o.0 + dx, o.1, o.2 + dz);
                    let mut drop = self.max_projection_height;
                    while self.project_through.test(r, bx, by - 1, bz) {
                        by -= 1;
                        drop -= 1;
                        if drop <= 0 {
                            break;
                        }
                    }
                    if let Some(s) = self.block.get_optional_state(r, rnd, bx, by, bz) {
                        r.set_block(bx, by, bz, s, UPDATE_CLIENTS);
                    }
                }
            }
        }
        true
    }
}

// ---------------------------------------------------------------- single block pillar

pub struct SingleBlockPillar {
    block: Arc<Provider>,
    can_replace: BlockPredicate,
    direction: Dir,
    chance_to_continue: f32,
    cap: Option<Arc<PlacedFeature>>,
}

impl SingleBlockPillar {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        let direction = dir_of(get(v, "direction")?)?;
        if direction.is_horizontal() {
            return err("direction must be vertical");
        }
        Ok(SingleBlockPillar {
            block: l.provider(get(v, "block")?)?,
            can_replace: match v.get("can_replace") {
                Some(p) => BlockPredicate::parse(l, p)?,
                None => BlockPredicate::True,
            },
            direction,
            chance_to_continue: match v.get("chance_to_continue") {
                Some(_) => chance(v, "chance_to_continue")?,
                None => 1.0,
            },
            cap: match v.get("cap_feature") {
                Some(c) => Some(l.placed_feature(c)?),
                None => None,
            },
        })
    }
}

impl FeatureImpl for SingleBlockPillar {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        let dy = self.direction.step().1;
        let (x, mut y, z) = o;
        while self.can_replace.test(r, x, y, z) && rnd.next_float() < self.chance_to_continue && !r.is_outside_build_height(y) {
            let s = self.block.get_state(r, rnd, x, y, z);
            r.set_block(x, y, z, s, UPDATE_CLIENTS);
            y += dy;
        }
        y -= dy;
        if let Some(c) = &self.cap {
            c.place(r, rnd, (x, y, z));
        }
        true
    }
}
