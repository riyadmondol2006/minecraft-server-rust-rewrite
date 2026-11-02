//! vanilla Nether and End features: huge fungus, delta, stepped column cluster (basalt columns),
//! end spike (+ crystal entity), end island, chorus plant, end gateway, end platform, end podium,
//! void start platform.

use mc_data::{Block, BlockState};
use serde_json::Value;

use super::FeatureLoader;
use super::blocks::{self, Dir, Support, T, blk, random_horizontal};
use super::f_simple::manhattan_ordered;
use super::other_kinds::FeatureImpl;
use super::predicate::{BlockList, BlockPredicate};
use super::provider::Provider;
use crate::density::DfError;
use crate::density::parse::PResult;
use crate::proto::GenEntity;
use crate::random::{LegacyRandom, Rng};
use crate::region::WorldGenRegion;
use crate::valueprov::{IntProvider, get, get_i32, mth_next_int, opt_bool};
use std::sync::Arc;

type P = (i32, i32, i32);
const UPDATE_ALL: i32 = 3;

#[inline]
fn st(r: &WorldGenRegion, p: P) -> BlockState {
    r.block(p.0, p.1, p.2)
}

#[inline]
fn set(r: &mut WorldGenRegion, p: P, s: BlockState) {
    r.set_block(p.0, p.1, p.2, s, UPDATE_ALL);
}

#[inline]
fn add(p: P, d: Dir) -> P {
    let (dx, dy, dz) = d.step();
    (p.0 + dx, p.1 + dy, p.2 + dz)
}

fn pos3(v: &Value) -> PResult<P> {
    crate::feature::predicate::vec3i(v, 30_000_000)
}

// ------------------------------------------------------------------------------- huge fungus

/// vanilla `HugeFungusFeature`.
pub struct HugeFungus {
    valid_base: Block,
    stem: BlockState,
    hat: BlockState,
    decor: BlockState,
    replaceable: BlockPredicate,
    planted: bool,
}

impl HugeFungus {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        Ok(HugeFungus {
            valid_base: l.block_state(get(v, "valid_base_block")?)?.block(),
            stem: l.block_state(get(v, "stem_state")?)?,
            hat: l.block_state(get(v, "hat_state")?)?,
            decor: l.block_state(get(v, "decor_state")?)?,
            replaceable: BlockPredicate::parse(l, get(v, "replaceable_blocks")?)?,
            planted: opt_bool(v, "planted", false)?,
        })
    }

    fn is_replaceable(&self, r: &WorldGenRegion, p: P, check_plants: bool) -> bool {
        blocks::can_be_replaced(st(r, p)) || (check_plants && self.replaceable.test(r, p.0, p.1, p.2))
    }

    fn weeping_vines(r: &mut WorldGenRegion, rnd: &mut dyn Rng, hat: P) {
        let mut p = (hat.0, hat.1 - 1, hat.2);
        if !r.is_empty_block(p.0, p.1, p.2) {
            return;
        }
        let mut goal = mth_next_int(rnd, 1, 5);
        if rnd.next_int_bound(7) == 0 {
            goal *= 2;
        }
        let b = blk();
        for h in 0..=goal {
            if r.is_empty_block(p.0, p.1, p.2) {
                if h == goal || !r.is_empty_block(p.0, p.1 - 1, p.2) {
                    let age = mth_next_int(rnd, 23, 25);
                    r.set_block(p.0, p.1, p.2, blocks::set_int(b.weeping_vines.default_state(), "age", age), 2);
                    break;
                }
                r.set_block(p.0, p.1, p.2, b.weeping_vines_plant.default_state(), 2);
            }
            p.1 -= 1;
        }
    }

    fn hat_block(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, p: P, decor: f32, hat: f32, vines: f32) {
        if rnd.next_float() < decor {
            set(r, p, self.decor);
        } else if rnd.next_float() < hat {
            set(r, p, self.hat);
            if rnd.next_float() < vines {
                Self::weeping_vines(r, rnd, p);
            }
        }
    }

    fn hat_drop_block(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, p: P, vines: bool) {
        if st(r, (p.0, p.1 - 1, p.2)).block() == self.hat.block() {
            set(r, p, self.hat);
        } else if (rnd.next_float() as f64) < 0.15 {
            set(r, p, self.hat);
            if vines && rnd.next_int_bound(11) == 0 {
                Self::weeping_vines(r, rnd, p);
            }
        }
    }
}

impl FeatureImpl for HugeFungus {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: P) -> bool {
        if st(r, (o.0, o.1 - 1, o.2)).block() != self.valid_base {
            return false;
        }
        let mut total = mth_next_int(rnd, 4, 13);
        if rnd.next_int_bound(12) == 0 {
            total *= 2;
        }
        if !self.planted && o.1 + total + 1 >= r.core.gen_depth() {
            return false;
        }
        let huge = !self.planted && rnd.next_float() < 0.06;
        r.set_block(o.0, o.1, o.2, BlockState::AIR, 260);
        // placeStem
        let sr: i32 = if huge { 1 } else { 0 };
        for dx in -sr..=sr {
            for dz in -sr..=sr {
                let corner = huge && dx.abs() == sr && dz.abs() == sr;
                for dy in 0..total {
                    let p = (o.0 + dx, o.1 + dy, o.2 + dz);
                    if !self.is_replaceable(r, p, true) {
                        continue;
                    }
                    if self.planted {
                        // vanilla: destroyBlock(pos, true) when not air, then setBlock(stem, 3)
                        if !st(r, p).is_air() {
                            r.destroy_block(p.0, p.1, p.2);
                        }
                        r.set_block(p.0, p.1, p.2, self.stem, 3);
                    } else if corner {
                        if rnd.next_float() < 0.1 {
                            set(r, p, self.stem);
                        }
                    } else {
                        set(r, p, self.stem);
                    }
                }
            }
        }
        // placeHat
        let vines = self.hat.block() == blk().nether_wart_block;
        let hat_height = (rnd.next_int_bound(1 + total / 3) + 5).min(total);
        let hat_start = total - hat_height;
        for dy in hat_start..=total {
            let mut radius = if dy < total - rnd.next_int_bound(3) { 2 } else { 1 };
            if hat_height > 8 && dy < hat_start + 4 {
                radius = 3;
            }
            if huge {
                radius += 1;
            }
            for dx in -radius..=radius {
                for dz in -radius..=radius {
                    let ex = dx == -radius || dx == radius;
                    let ez = dz == -radius || dz == radius;
                    let inside = !ex && !ez && dy != total;
                    let corner = ex && ez;
                    let bottom = dy < hat_start + 3;
                    let p = (o.0 + dx, o.1 + dy, o.2 + dz);
                    if !self.is_replaceable(r, p, false) {
                        continue;
                    }
                    if bottom {
                        if !inside {
                            self.hat_drop_block(r, rnd, p, vines);
                        }
                    } else if inside {
                        self.hat_block(r, rnd, p, 0.1, 0.2, if vines { 0.1 } else { 0.0 });
                    } else if corner {
                        self.hat_block(r, rnd, p, 0.01, 0.7, if vines { 0.083 } else { 0.0 });
                    } else {
                        self.hat_block(r, rnd, p, 5.0e-4, 0.98, if vines { 0.07 } else { 0.0 });
                    }
                }
            }
        }
        true
    }
}

// ------------------------------------------------------------------------------- delta

/// vanilla `DeltaFeature`.
pub struct Delta {
    contents: BlockState,
    rim: BlockState,
    size: IntProvider,
    rim_size: IntProvider,
}

impl Delta {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        Ok(Delta {
            contents: l.block_state(get(v, "contents")?)?,
            rim: l.block_state(get(v, "rim")?)?,
            size: IntProvider::parse_range(get(v, "size")?, 0, 16)?,
            rim_size: IntProvider::parse_range(get(v, "rim_size")?, 0, 16)?,
        })
    }

    fn is_clear(&self, r: &WorldGenRegion, p: P) -> bool {
        let s = st(r, p);
        if s.block() == self.contents.block() {
            return false;
        }
        let b = blk();
        let k = s.block();
        let cannot = [
            b.bedrock,
            Block::from_name("minecraft:nether_bricks").unwrap_or(b.bedrock),
            Block::from_name("minecraft:nether_brick_fence").unwrap_or(b.bedrock),
            Block::from_name("minecraft:nether_brick_stairs").unwrap_or(b.bedrock),
            Block::from_name("minecraft:nether_wart").unwrap_or(b.bedrock),
            b.chest,
            b.spawner,
        ];
        if cannot.contains(&k) {
            return false;
        }
        for d in Dir::ALL {
            let air = st(r, add(p, d)).is_air();
            if (air && d != Dir::Up) || (!air && d == Dir::Up) {
                return false;
            }
        }
        true
    }
}

impl FeatureImpl for Delta {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: P) -> bool {
        let mut any = false;
        let spawn_rim = rnd.next_double() < 0.9;
        let rim_x = if spawn_rim { self.rim_size.sample(rnd) } else { 0 };
        let rim_z = if spawn_rim { self.rim_size.sample(rnd) } else { 0 };
        let has_rim = spawn_rim && rim_x != 0 && rim_z != 0;
        let rx = self.size.sample(rnd);
        let rz = self.size.sample(rnd);
        let limit = rx.max(rz);
        manhattan_ordered(o, rx, 0, rz, rx + rz, |p| {
            if (p.0 - o.0).abs() + (p.1 - o.1).abs() + (p.2 - o.2).abs() > limit {
                return false;
            }
            if self.is_clear(r, p) {
                if has_rim {
                    any = true;
                    set(r, p, self.rim);
                }
                let q = (p.0 + rim_x, p.1, p.2 + rim_z);
                if self.is_clear(r, q) {
                    any = true;
                    set(r, q, self.contents);
                }
            }
            true
        });
        any
    }
}

// ------------------------------------------------------------------------------- basalt columns

/// vanilla `SteppedColumnClusterFeature` (26.3 basalt columns).
pub struct SteppedColumnCluster {
    block: Arc<Provider>,
    continue_through: BlockPredicate,
    can_replace: BlockPredicate,
    cannot_place_on: BlockList,
    cluster_reach: IntProvider,
    column_count: IntProvider,
    column_reach: IntProvider,
    height: IntProvider,
}

impl SteppedColumnCluster {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        Ok(SteppedColumnCluster {
            block: l.provider(get(v, "block")?)?,
            continue_through: BlockPredicate::parse(l, get(v, "continue_through")?)?,
            can_replace: BlockPredicate::parse(l, get(v, "can_replace")?)?,
            cannot_place_on: l.block_list(get(v, "cannot_place_on")?)?,
            cluster_reach: IntProvider::parse_range(get(v, "cluster_reach")?, 0, 13)?,
            column_count: IntProvider::parse_range(get(v, "column_count")?, 1, 150)?,
            column_reach: IntProvider::parse_range(get(v, "column_reach")?, 0, 3)?,
            height: IntProvider::parse_range(get(v, "height")?, 1, 10)?,
        })
    }

    fn can_place_at(&self, r: &WorldGenRegion, p: P) -> bool {
        if !self.can_replace.test(r, p.0, p.1, p.2) {
            return false;
        }
        let below = st(r, (p.0, p.1 - 1, p.2));
        !below.is_air() && !self.cannot_place_on.contains(below.block())
    }

    fn find_surface(&self, r: &WorldGenRegion, mut p: P, mut limit: i32) -> Option<P> {
        while p.1 > r.min_y() + 1 && limit > 0 {
            limit -= 1;
            if self.can_place_at(r, p) {
                return Some(p);
            }
            p.1 -= 1;
        }
        None
    }

    fn find_air(&self, r: &WorldGenRegion, mut p: P, mut limit: i32) -> Option<P> {
        while p.1 <= r.max_y() && limit > 0 {
            limit -= 1;
            let s = st(r, p);
            if self.cannot_place_on.contains(s.block()) {
                return None;
            }
            if s.is_air() {
                return Some(p);
            }
            p.1 += 1;
        }
        None
    }

    fn place_column(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: P, column_height: i32, reach: i32) -> bool {
        let mut any = false;
        // BlockPos.betweenClosed: x fastest, then y (single layer), then z
        for z in o.2 - reach..=o.2 + reach {
            for x in o.0 - reach..=o.0 + reach {
                let p = (x, o.1, z);
                let step_limit = (x - o.0).abs() + (z - o.2).abs();
                let col = if self.can_replace.test(r, p.0, p.1, p.2) {
                    self.find_surface(r, p, step_limit)
                } else {
                    self.find_air(r, p, step_limit)
                };
                let Some(mut c) = col else { continue };
                let mut blocks_y = column_height - step_limit / 2;
                while blocks_y >= 0 {
                    if self.can_replace.test(r, c.0, c.1, c.2) {
                        let s = self.block.get_state(r, rnd, c.0, c.1, c.2);
                        set(r, c, s);
                        c.1 += 1;
                        any = true;
                    } else {
                        if !self.continue_through.test(r, c.0, c.1, c.2) {
                            break;
                        }
                        c.1 += 1;
                    }
                    blocks_y -= 1;
                }
            }
        }
        any
    }
}

impl FeatureImpl for SteppedColumnCluster {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: P) -> bool {
        if !self.can_place_at(r, o) {
            return false;
        }
        let column_height = self.height.sample(rnd);
        let reach = column_height.min(self.cluster_reach.sample(rnd));
        let count = self.column_count.sample(rnd);
        let mut placed = false;
        // BlockPos.randomBetweenClosed: x, y, z drawn lazily before each column
        let (w, d) = (2 * reach + 1, 2 * reach + 1);
        for _ in 0..count {
            let p = (o.0 - reach + rnd.next_int_bound(w), o.1 + rnd.next_int_bound(1), o.2 - reach + rnd.next_int_bound(d));
            let blocks_y = column_height - ((p.0 - o.0).abs() + (p.1 - o.1).abs() + (p.2 - o.2).abs());
            if blocks_y >= 0 {
                let col_reach = self.column_reach.sample(rnd);
                placed |= self.place_column(r, rnd, p, blocks_y, col_reach);
            }
        }
        placed
    }
}

// ------------------------------------------------------------------------------- end

#[derive(Clone, Copy, Debug)]
struct Spike {
    x: i32,
    z: i32,
    radius: i32,
    height: i32,
    guarded: bool,
}

/// `EndSpikeFeature.getSpikesForLevel` (`SpikeCacheLoader`).
fn spikes_for_seed(seed: i64) -> Vec<Spike> {
    let mut r = LegacyRandom::new(seed);
    let key = r.next_long() & 65535;
    let mut sizes: Vec<i32> = (0..10).collect();
    let mut sr = LegacyRandom::new(key);
    let mut i = sizes.len();
    while i > 1 {
        let swap = sr.next_int_bound(i as i32) as usize;
        sizes.swap(i - 1, swap);
        i -= 1;
    }
    (0..10)
        .map(|i| {
            let a = 2.0 * (-std::f64::consts::PI + (std::f64::consts::PI / 10.0) * i as f64);
            let size = sizes[i as usize];
            Spike {
                x: (42.0 * a.cos()).floor() as i32,
                z: (42.0 * a.sin()).floor() as i32,
                radius: 2 + size / 3,
                height: 76 + size * 3,
                guarded: size == 1 || size == 2,
            }
        })
        .collect()
}

/// vanilla `EndSpikeFeature`.
pub struct EndSpike {
    spikes: Vec<Spike>,
    crystal_invulnerable: bool,
    beam_target: Option<P>,
}

impl EndSpike {
    pub fn parse(v: &Value) -> PResult<Self> {
        let a = get(v, "spikes")?.as_array().ok_or_else(|| DfError("spikes must be a list".into()))?;
        let mut spikes = Vec::new();
        for s in a {
            let gi = |k: &str| -> PResult<i32> { if s.get(k).is_some() { get_i32(s, k) } else { Ok(0) } };
            spikes.push(Spike {
                x: gi("centerX")?,
                z: gi("centerZ")?,
                radius: gi("radius")?,
                height: gi("height")?,
                guarded: opt_bool(s, "guarded", false)?,
            });
        }
        Ok(EndSpike {
            spikes,
            crystal_invulnerable: opt_bool(v, "crystal_invulnerable", false)?,
            beam_target: match v.get("crystal_beam_target") {
                Some(t) => Some(pos3(t)?),
                None => None,
            },
        })
    }

    fn place_spike(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, s: Spike) {
        let b = blk();
        let rad = s.radius;
        let obsidian = b.obsidian.default_state();
        // BlockPos.betweenClosed: x fastest, then y, then z
        for z in s.z - rad..=s.z + rad {
            for y in r.min_y()..=s.height + 10 {
                for x in s.x - rad..=s.x + rad {
                    let (dx, dz) = ((x - s.x) as f64, (z - s.z) as f64);
                    if dx * dx + dz * dz <= (rad * rad + 1) as f64 && y < s.height {
                        set(r, (x, y, z), obsidian);
                    } else if y > 65 {
                        set(r, (x, y, z), BlockState::AIR);
                    }
                }
            }
        }
        if s.guarded {
            for dx in -2i32..=2 {
                for dz in -2i32..=2 {
                    for dy in 0..=3 {
                        let x_side = dx.abs() == 2;
                        let z_side = dz.abs() == 2;
                        let top = dy == 3;
                        if x_side || z_side || top {
                            let x_edge = dx == -2 || dx == 2 || top;
                            let z_edge = dz == -2 || dz == 2 || top;
                            let mut bars = b.iron_bars.default_state();
                            bars = blocks::set_bool(bars, "north", x_edge && dz != -2);
                            bars = blocks::set_bool(bars, "south", x_edge && dz != 2);
                            bars = blocks::set_bool(bars, "west", z_edge && dx != -2);
                            bars = blocks::set_bool(bars, "east", z_edge && dx != 2);
                            set(r, (s.x + dx, s.height + dy, s.z + dz), bars);
                        }
                    }
                }
            }
        }
        // EndCrystal at (x + 0.5, height + 1, z + 0.5), yaw nextFloat * 360
        let yaw = rnd.next_float() * 360.0f32;
        let mut extra = vec![("yaw".to_string(), format!("{yaw}")), ("invulnerable".to_string(), self.crystal_invulnerable.to_string())];
        if let Some(t) = self.beam_target {
            extra.push(("beam_target".to_string(), format!("{},{},{}", t.0, t.1, t.2)));
        }
        r.add_entity(GenEntity { id: "minecraft:end_crystal", pos: (s.x as f64 + 0.5, (s.height + 1) as f64, s.z as f64 + 0.5), extra });
        let crystal = (s.x, s.height + 1, s.z);
        set(r, (crystal.0, crystal.1 - 1, crystal.2), b.bedrock.default_state());
        let fire = fire_state(r, crystal);
        set(r, crystal, fire);
    }
}

/// `BaseFireBlock.getState(level, pos)` (soul fire on soul-fire bases, otherwise `FireBlock`
/// placement state with burnable-neighbour faces).
fn fire_state(r: &WorldGenRegion, p: P) -> BlockState {
    let b = blk();
    let below = st(r, (p.0, p.1 - 1, p.2));
    if r.tags().is(below, T::SoulFireBaseBlocks) {
        return b.soul_fire.default_state();
    }
    let burns = |s: BlockState| super::fire::ignite_odds(s) > 0;
    if !burns(below) && !blocks::is_face_sturdy(below, Dir::Up, Support::Full) {
        let mut s = b.fire.default_state();
        for d in [Dir::Up, Dir::North, Dir::South, Dir::West, Dir::East] {
            s = blocks::set_bool(s, d.name(), burns(st(r, add(p, d))));
        }
        s
    } else {
        b.fire.default_state()
    }
}

impl FeatureImpl for EndSpike {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: P) -> bool {
        let spikes = if self.spikes.is_empty() { spikes_for_seed(r.seed()) } else { self.spikes.clone() };
        for s in spikes {
            if (o.0 >> 4) == (s.x >> 4) && (o.2 >> 4) == (s.z >> 4) {
                self.place_spike(r, rnd, s);
            }
        }
        true
    }
}

/// vanilla `EndIslandFeature`.
pub struct EndIsland;

impl FeatureImpl for EndIsland {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: P) -> bool {
        let end_stone = blk().end_stone.default_state();
        let mut size = rnd.next_int_bound(3) as f32 + 4.0f32;
        let mut y = 0;
        while size > 0.5f32 {
            let (lo, hi) = ((-size).floor() as i32, (size as f64).ceil() as i32);
            for x in lo..=hi {
                for z in lo..=hi {
                    if ((x * x + z * z) as f32) <= (size + 1.0f32) * (size + 1.0f32) {
                        set(r, (o.0 + x, o.1 + y, o.2 + z), end_stone);
                    }
                }
            }
            size -= rnd.next_int_bound(2) as f32 + 0.5f32;
            y -= 1;
        }
        true
    }
}

/// vanilla `ChorusPlantBlock.getStateWithConnections`.
fn chorus_connections(r: &WorldGenRegion, p: P, block: Block) -> BlockState {
    let b = blk();
    let is = |s: BlockState| s.block() == block || s.block() == b.chorus_flower;
    let down = st(r, (p.0, p.1 - 1, p.2));
    let mut s = block.default_state();
    s = blocks::set_bool(s, "down", is(down) || r.tags().is(down, T::SupportsChorusPlant));
    s = blocks::set_bool(s, "up", is(st(r, (p.0, p.1 + 1, p.2))));
    s = blocks::set_bool(s, "north", is(st(r, add(p, Dir::North))));
    s = blocks::set_bool(s, "east", is(st(r, add(p, Dir::East))));
    s = blocks::set_bool(s, "south", is(st(r, add(p, Dir::South))));
    blocks::set_bool(s, "west", is(st(r, add(p, Dir::West))))
}

fn all_neighbors_empty(r: &WorldGenRegion, p: P, ignore: Option<Dir>) -> bool {
    Dir::HORIZONTAL.iter().all(|d| Some(*d) == ignore || r.is_empty_block(add(p, *d).0, p.1, add(p, *d).2))
}

/// `ChorusFlowerBlock.growTreeRecursive`.
fn grow_chorus(r: &mut WorldGenRegion, rnd: &mut dyn Rng, current: P, start: P, spread: i32, depth: i32) {
    let b = blk();
    let plant = b.chorus_plant;
    let mut height = rnd.next_int_bound(4) + 1;
    if depth == 0 {
        height += 1;
    }
    for i in 0..height {
        let t = (current.0, current.1 + i + 1, current.2);
        if !all_neighbors_empty(r, t, None) {
            return;
        }
        let s = chorus_connections(r, t, plant);
        r.set_block(t.0, t.1, t.2, s, 2);
        let below = (t.0, t.1 - 1, t.2);
        let s = chorus_connections(r, below, plant);
        r.set_block(below.0, below.1, below.2, s, 2);
    }
    let mut placed_stem = false;
    if depth < 4 {
        let mut stems = rnd.next_int_bound(4);
        if depth == 0 {
            stems += 1;
        }
        for _ in 0..stems {
            let d = random_horizontal(rnd);
            let t = add((current.0, current.1 + height, current.2), d);
            if (t.0 - start.0).abs() < spread
                && (t.2 - start.2).abs() < spread
                && r.is_empty_block(t.0, t.1, t.2)
                && r.is_empty_block(t.0, t.1 - 1, t.2)
                && all_neighbors_empty(r, t, Some(d.opposite()))
            {
                placed_stem = true;
                let s = chorus_connections(r, t, plant);
                r.set_block(t.0, t.1, t.2, s, 2);
                let back = add(t, d.opposite());
                let s = chorus_connections(r, back, plant);
                r.set_block(back.0, back.1, back.2, s, 2);
                grow_chorus(r, rnd, t, start, spread, depth + 1);
            }
        }
    }
    if !placed_stem {
        let top = (current.0, current.1 + height, current.2);
        r.set_block(top.0, top.1, top.2, blocks::set_int(b.chorus_flower.default_state(), "age", 5), 2);
    }
}

/// vanilla `ChorusPlantFeature` (`ChorusFlowerBlock.generatePlant(level, pos, random, 8)`).
pub struct ChorusPlant;

impl FeatureImpl for ChorusPlant {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: P) -> bool {
        if !(r.is_empty_block(o.0, o.1, o.2) && r.tags().is(st(r, (o.0, o.1 - 1, o.2)), T::SupportsChorusPlant)) {
            return false;
        }
        let s = chorus_connections(r, o, blk().chorus_plant);
        r.set_block(o.0, o.1, o.2, s, 2);
        grow_chorus(r, rnd, o, o, 8, 0);
        true
    }
}

/// vanilla `EndGatewayFeature`.
pub struct EndGateway {
    exit: Option<P>,
    exact: bool,
}

impl EndGateway {
    pub fn parse(v: &Value) -> PResult<Self> {
        Ok(EndGateway {
            exit: match v.get("exit") {
                Some(e) => Some(pos3(e)?),
                None => None,
            },
            exact: get(v, "exact")?.as_bool().ok_or_else(|| DfError("exact must be a boolean".into()))?,
        })
    }
}

impl FeatureImpl for EndGateway {
    fn place(&self, r: &mut WorldGenRegion, _rnd: &mut dyn Rng, o: P) -> bool {
        let b = blk();
        for z in o.2 - 1..=o.2 + 1 {
            for y in o.1 - 2..=o.1 + 2 {
                for x in o.0 - 1..=o.0 + 1 {
                    let (sx, sy, sz) = (x == o.0, y == o.1, z == o.2);
                    let end = (y - o.1).abs() == 2;
                    let p = (x, y, z);
                    if sx && sy && sz {
                        set(r, p, b.end_gateway.default_state());
                        if let Some(e) = self.exit
                            && let Some(be) = r.block_entity_mut(x, y, z)
                        {
                            be.extra.push(("exit_portal".into(), format!("{},{},{}", e.0, e.1, e.2)));
                            be.extra.push(("exact_teleport".into(), self.exact.to_string()));
                        }
                    } else if sy {
                        set(r, p, BlockState::AIR);
                    } else if (end && sx && sz) || ((sx || sz) && !end) {
                        set(r, p, b.bedrock.default_state());
                    } else {
                        set(r, p, BlockState::AIR);
                    }
                }
            }
        }
        true
    }
}

/// vanilla `EndPlatformFeature` (`createEndPlatform(level, origin, false)`).
pub struct EndPlatform;

impl FeatureImpl for EndPlatform {
    fn place(&self, r: &mut WorldGenRegion, _rnd: &mut dyn Rng, o: P) -> bool {
        let obsidian = blk().obsidian;
        for dz in -2..=2 {
            for dx in -2..=2 {
                for dy in -1..3 {
                    let p = (o.0 + dx, o.1 + dy, o.2 + dz);
                    let want = if dy == -1 { obsidian.default_state() } else { BlockState::AIR };
                    if st(r, p).block() != want.block() {
                        set(r, p, want);
                    }
                }
            }
        }
        true
    }
}

/// vanilla `EndPodiumFeature` (exit portal; used by the dragon fight, not by biome decoration).
pub struct EndPodium {
    active: bool,
}

impl EndPodium {
    pub fn parse(v: &Value) -> PResult<Self> {
        Ok(EndPodium { active: opt_bool(v, "active", false)? })
    }
}

impl FeatureImpl for EndPodium {
    fn place(&self, r: &mut WorldGenRegion, _rnd: &mut dyn Rng, o: P) -> bool {
        let b = blk();
        let end_portal = b.end_portal.default_state();
        let closer = |p: P, d: f64| {
            let (dx, dy, dz) = ((p.0 - o.0) as f64, (p.1 - o.1) as f64, (p.2 - o.2) as f64);
            dx * dx + dy * dy + dz * dz < d * d
        };
        for z in o.2 - 4..=o.2 + 4 {
            for y in o.1 - 1..=o.1 + 32 {
                for x in o.0 - 4..=o.0 + 4 {
                    let p = (x, y, z);
                    let inside_rim = closer(p, 2.5);
                    if !(inside_rim || closer(p, 3.5)) {
                        continue;
                    }
                    // `active` drops the previous block first (destroyBlock); no drops during worldgen.
                    if y < o.1 {
                        set(r, p, if inside_rim { b.bedrock.default_state() } else { b.end_stone.default_state() });
                    } else if y > o.1 {
                        set(r, p, BlockState::AIR);
                    } else if !inside_rim {
                        set(r, p, b.bedrock.default_state());
                    } else if self.active {
                        set(r, p, end_portal);
                    } else {
                        set(r, p, BlockState::AIR);
                    }
                }
            }
        }
        for y in 0..4 {
            set(r, (o.0, o.1 + y, o.2), b.bedrock.default_state());
        }
        let wall_torch = Block::from_name("minecraft:wall_torch").map(|t| t.default_state()).unwrap_or(BlockState::AIR);
        for d in Dir::HORIZONTAL {
            set(r, add((o.0, o.1 + 2, o.2), d), blocks::set(wall_torch, "facing", d.name()));
        }
        true
    }
}

/// vanilla `VoidStartPlatformFeature` (superflat "the void" preset).
pub struct VoidStartPlatform;

impl FeatureImpl for VoidStartPlatform {
    fn place(&self, r: &mut WorldGenRegion, _rnd: &mut dyn Rng, o: P) -> bool {
        let (cx, cz) = (o.0 >> 4, o.2 >> 4);
        if cx.abs().max(cz.abs()) > 1 {
            return true;
        }
        let origin = (8, o.1 + 3, 8);
        let b = blk();
        for z in cz * 16..=cz * 16 + 15 {
            for x in cx * 16..=cx * 16 + 15 {
                if (origin.0 - x).abs().max((origin.2 - z).abs()) <= 16 {
                    let s = if (x, origin.1, z) == origin { b.cobblestone.default_state() } else { b.stone.default_state() };
                    r.set_block(x, origin.1, z, s, 2);
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn spike_ring_positions() {
        let s = super::spikes_for_seed(12345);
        assert_eq!(s.len(), 10);
        assert_eq!((s[0].x, s[0].z), (42, 0));
        assert_eq!((s[5].x, s[5].z), (-42, -1));
        let mut sizes: Vec<i32> = s.iter().map(|x| (x.height - 76) / 3).collect();
        sizes.sort();
        assert_eq!(sizes, (0..10).collect::<Vec<_>>());
    }
}
