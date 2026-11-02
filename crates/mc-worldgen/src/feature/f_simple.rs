//! vanilla features: `underwater_magma`, `vines`, `bamboo`, `block_blob`, `block_pile`,
//! `blue_ice`, `netherrack_replace_blobs`, `replace_single_block`, `fill_layer`, `root_system`.

use std::sync::{Arc, OnceLock};

use mc_data::{Block, BlockState};
use serde_json::Value;

use super::blocks::{self, Dir, FluidKind, Support, T, blk};
use super::kinds::Replacement;
use super::predicate::{BlockList, BlockPredicate};
use super::provider::Provider;
use super::rule_test::RuleTest;
use super::survive::{can_attach_to, can_survive};
use super::{FeatureImpl, FeatureLoader, PlacedFeature};
use crate::density::DfError;
use crate::density::parse::{PResult, int_value};
use crate::proto::Hm;
use crate::random::Rng;
use crate::region::{UPDATE_CLIENTS, WorldGenRegion};
use crate::valueprov::{IntProvider, get, get_f32};

fn err<T>(m: impl Into<String>) -> PResult<T> {
    Err(DfError(m.into()))
}

fn int_in(v: &Value, key: &str, min: i32, max: i32) -> PResult<i32> {
    let i = int_value(get(v, key)?)?;
    if !(min..=max).contains(&i) {
        return err(format!("{key} out of range [{min}, {max}]"));
    }
    Ok(i)
}

/// `occlusion face of state in d is a full square` (vanilla `isShapeFullBlock(getFaceOcclusionShape(d))`).
fn occlusion_face_full(s: BlockState, d: Dir) -> bool {
    static T: OnceLock<Vec<u8>> = OnceLock::new();
    let t = T.get_or_init(|| {
        let mut v = vec![0u8; BlockState::COUNT];
        for (i, out) in v.iter_mut().enumerate() {
            let st = BlockState(i as u16);
            if !st.physical().can_occlude {
                continue;
            }
            for d in Dir::ALL {
                if blocks::shape_face_full(st.occlusion_shapes(), d) {
                    *out |= 1 << (d as usize);
                }
            }
        }
        v
    });
    t[s.0 as usize] & (1 << (d as usize)) != 0
}

// ---------------------------------------------------------------- underwater magma

pub struct UnderwaterMagma {
    floor_search_range: i32,
    radius: i32,
    probability: f32,
}

impl UnderwaterMagma {
    pub fn parse(v: &Value) -> PResult<Self> {
        let p = get_f32(v, "placement_probability_per_valid_position")?;
        if !(0.0..=1.0).contains(&p) {
            return err("probability out of range");
        }
        Ok(UnderwaterMagma {
            floor_search_range: int_in(v, "floor_search_range", 0, 512)?,
            radius: int_in(v, "placement_radius_around_floor", 0, 64)?,
            probability: p,
        })
    }

    fn visible_from_outside(r: &WorldGenRegion, x: i32, y: i32, z: i32, covered: Dir) -> bool {
        !occlusion_face_full(r.block(x, y, z), covered)
    }
}

impl FeatureImpl for UnderwaterMagma {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        let water = blk().water;
        // Column.scan(level, origin, range, is(WATER), !is(WATER)).getFloor()
        if r.block(o.0, o.1, o.2).block() != water {
            return false;
        }
        let mut y = o.1;
        let mut i = 1;
        while i < self.floor_search_range && r.block(o.0, y, o.2).block() == water {
            y -= 1;
            i += 1;
        }
        if r.block(o.0, y, o.2).block() == water {
            return false;
        }
        let floor = y;
        let rad = self.radius;
        let magma = blk().magma_block.default_state();
        let mut placed = 0;
        for pz in o.2 - rad..=o.2 + rad {
            for py in floor - rad..=floor + rad {
                for px in o.0 - rad..=o.0 + rad {
                    if rnd.next_float() >= self.probability {
                        continue;
                    }
                    let s = r.block(px, py, pz);
                    if s.block() == water || s.is_air() || Self::visible_from_outside(r, px, py - 1, pz, Dir::Up) {
                        continue;
                    }
                    let mut ok = true;
                    for d in Dir::HORIZONTAL {
                        let (dx, _, dz) = d.step();
                        if Self::visible_from_outside(r, px + dx, py, pz + dz, d.opposite()) {
                            ok = false;
                            break;
                        }
                    }
                    if ok {
                        r.set_block(px, py, pz, magma, UPDATE_CLIENTS);
                        placed += 1;
                    }
                }
            }
        }
        placed > 0
    }
}

// ---------------------------------------------------------------- vines

pub struct Vines;

impl FeatureImpl for Vines {
    fn place(&self, r: &mut WorldGenRegion, _rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        if !r.is_empty_block(o.0, o.1, o.2) {
            return false;
        }
        for d in Dir::ALL {
            if d == Dir::Down {
                continue;
            }
            let (dx, dy, dz) = d.step();
            if can_attach_to(r.block(o.0 + dx, o.1 + dy, o.2 + dz), d) {
                let s = blocks::set_bool(blk().vine.default_state(), d.name(), true);
                r.set_block(o.0, o.1, o.2, s, UPDATE_CLIENTS);
                return true;
            }
        }
        false
    }
}

// ---------------------------------------------------------------- bamboo

pub struct Bamboo {
    probability: f32,
}

impl Bamboo {
    pub fn parse(v: &Value) -> PResult<Self> {
        let p = get_f32(v, "probability")?;
        if !(0.0..=1.0).contains(&p) {
            return err("probability out of range");
        }
        Ok(Bamboo { probability: p })
    }
}

impl FeatureImpl for Bamboo {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        let b = blk();
        let trunk = blocks::set(blocks::set(blocks::set_int(b.bamboo.default_state(), "age", 1), "leaves", "none"), "stage", "0");
        let final_large = blocks::set(blocks::set(trunk, "leaves", "large"), "stage", "1");
        let top_large = blocks::set(trunk, "leaves", "large");
        let top_small = blocks::set(trunk, "leaves", "small");
        let (x, z) = (o.0, o.2);
        let mut y = o.1;
        if !r.is_empty_block(x, y, z) {
            return false;
        }
        if can_survive(r, b.bamboo.default_state(), x, y, z) {
            let height = rnd.next_int_bound(12) + 5;
            if rnd.next_float() < self.probability {
                let rad = rnd.next_int_bound(4) + 1;
                for xx in x - rad..=x + rad {
                    for zz in z - rad..=z + rad {
                        let (xd, zd) = (xx - x, zz - z);
                        if xd * xd + zd * zd <= rad * rad {
                            let py = r.height(Hm::WorldSurface, xx, zz) - 1;
                            if r.tags().is(r.block(xx, py, zz), T::BeneathBambooPodzolReplaceable) {
                                r.set_block(xx, py, zz, b.podzol.default_state(), UPDATE_CLIENTS);
                            }
                        }
                    }
                }
            }
            let mut i = 0;
            while i < height && r.is_empty_block(x, y, z) {
                r.set_block(x, y, z, trunk, UPDATE_CLIENTS);
                y += 1;
                i += 1;
            }
            if y - o.1 >= 3 {
                r.set_block(x, y, z, final_large, UPDATE_CLIENTS);
                r.set_block(x, y - 1, z, top_large, UPDATE_CLIENTS);
                r.set_block(x, y - 2, z, top_small, UPDATE_CLIENTS);
            }
        }
        true
    }
}

// ---------------------------------------------------------------- block blob

pub struct BlockBlob {
    state: BlockState,
    can_place_on: BlockPredicate,
}

impl BlockBlob {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        Ok(BlockBlob { state: l.block_state(get(v, "state")?)?, can_place_on: BlockPredicate::parse(l, get(v, "can_place_on")?)? })
    }
}

impl FeatureImpl for BlockBlob {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        let (mut x, mut y, mut z) = o;
        while y > r.min_y() + 3 && !self.can_place_on.test(r, x, y - 1, z) {
            y -= 1;
        }
        if y <= r.min_y() + 3 {
            return false;
        }
        for _ in 0..3 {
            let xr = rnd.next_int_bound(2);
            let yr = rnd.next_int_bound(2);
            let zr = rnd.next_int_bound(2);
            let tr = (xr + yr + zr) as f32 * 0.333f32 + 0.5f32;
            let tr2 = (tr * tr) as f64;
            for pz in z - zr..=z + zr {
                for py in y - yr..=y + yr {
                    for px in x - xr..=x + xr {
                        let (dx, dy, dz) = ((px - x) as f64, (py - y) as f64, (pz - z) as f64);
                        if dx * dx + dy * dy + dz * dz <= tr2 {
                            r.set_block(px, py, pz, self.state, 3);
                        }
                    }
                }
            }
            let ox = -1 + rnd.next_int_bound(2);
            let oy = -rnd.next_int_bound(2);
            let oz = -1 + rnd.next_int_bound(2);
            x += ox;
            y += oy;
            z += oz;
        }
        true
    }
}

// ---------------------------------------------------------------- block pile

pub struct BlockPile {
    state: Arc<Provider>,
}

impl BlockPile {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        Ok(BlockPile { state: l.provider(get(v, "state_provider")?)? })
    }

    fn try_place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, x: i32, y: i32, z: i32) {
        if !r.is_empty_block(x, y, z) {
            return;
        }
        let below = r.block(x, y - 1, z);
        let may = if below.block() == Block::from_name("minecraft:dirt_path").unwrap_or(blk().air) {
            rnd.next_bool()
        } else {
            blocks::is_face_sturdy(below, Dir::Up, Support::Full)
        };
        if may {
            let s = self.state.get_state(r, rnd, x, y, z);
            r.set_block(x, y, z, s, 260);
        }
    }
}

impl FeatureImpl for BlockPile {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        if o.1 < r.min_y() + 5 {
            return false;
        }
        let xr = 2 + rnd.next_int_bound(2);
        let zr = 2 + rnd.next_int_bound(2);
        for pz in o.2 - zr..=o.2 + zr {
            for py in o.1..=o.1 + 1 {
                for px in o.0 - xr..=o.0 + xr {
                    let (xd, zd) = (o.0 - px, o.2 - pz);
                    let a = rnd.next_float() * 10.0f32;
                    let lim = a - rnd.next_float() * 6.0f32;
                    // the second random draw only happens when the first test fails
                    if ((xd * xd + zd * zd) as f32) <= lim || (rnd.next_float() as f64) < 0.031 {
                        self.try_place(r, rnd, px, py, pz);
                    }
                }
            }
        }
        true
    }
}

// ---------------------------------------------------------------- blue ice

pub struct BlueIce;

impl FeatureImpl for BlueIce {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        let b = blk();
        let (x, y, z) = o;
        if y > r.sea_level() - 1 {
            return false;
        }
        if r.block(x, y, z).block() != b.water && r.block(x, y - 1, z).block() != b.water {
            return false;
        }
        let found = Dir::ALL.iter().any(|d| {
            let (dx, dy, dz) = d.step();
            *d != Dir::Down && r.block(x + dx, y + dy, z + dz).block() == b.packed_ice
        });
        if !found {
            return false;
        }
        let blue = b.blue_ice.default_state();
        r.set_block(x, y, z, blue, UPDATE_CLIENTS);
        for _ in 0..200 {
            let a = rnd.next_int_bound(5);
            let y_off = a - rnd.next_int_bound(6);
            let mut xz = 3;
            if y_off < 2 {
                xz += y_off / 2;
            }
            if xz >= 1 {
                let a = rnd.next_int_bound(xz);
                let dx = a - rnd.next_int_bound(xz);
                let a = rnd.next_int_bound(xz);
                let dz = a - rnd.next_int_bound(xz);
                let (px, py, pz) = (x + dx, y + y_off, z + dz);
                let s = r.block(px, py, pz);
                if s.is_air() || s.block() == b.water || s.block() == b.packed_ice || s.block() == b.ice {
                    for d in Dir::ALL {
                        let (ex, ey, ez) = d.step();
                        if r.block(px + ex, py + ey, pz + ez).block() == b.blue_ice {
                            r.set_block(px, py, pz, blue, UPDATE_CLIENTS);
                            break;
                        }
                    }
                }
            }
        }
        true
    }
}

// ---------------------------------------------------------------- netherrack replace blobs

pub struct ReplaceBlobs {
    target: BlockState,
    state: BlockState,
    radius: IntProvider,
}

impl ReplaceBlobs {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        Ok(ReplaceBlobs {
            target: l.block_state(get(v, "target")?)?,
            state: l.block_state(get(v, "state")?)?,
            radius: IntProvider::parse_range(get(v, "radius")?, 0, 12)?,
        })
    }
}

/// vanilla `BlockPos.withinBoxByManhattanDistance` iteration (increasing Manhattan depth, z mirrored).
pub fn manhattan_ordered(origin: (i32, i32, i32), rx: i32, ry: i32, rz: i32, max_depth: i32, mut f: impl FnMut((i32, i32, i32)) -> bool) {
    let (ox, oy, oz) = origin;
    let mut depth = 0;
    let mut max_x = 0;
    let mut max_y = 0;
    let mut x = 0;
    let mut y = 0;
    loop {
        if y > max_y {
            x += 1;
            if x > max_x {
                depth += 1;
                if depth > max_depth {
                    return;
                }
                max_x = rx.min(depth);
                x = -max_x;
            }
            max_y = ry.min(depth - x.abs());
            y = -max_y;
        }
        let (xx, yy) = (x, y);
        let zz = depth - xx.abs() - yy.abs();
        y += 1;
        if zz <= rz {
            if !f((ox + xx, oy + yy, oz + zz)) {
                return;
            }
            if zz != 0 && !f((ox + xx, oy + yy, oz - zz)) {
                return;
            }
        }
    }
}

impl FeatureImpl for ReplaceBlobs {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        let target = self.target.block();
        let mut cy = o.1.clamp(r.min_y() + 1, r.max_y());
        let center = loop {
            if cy <= r.min_y() + 1 {
                return false;
            }
            if r.block(o.0, cy, o.2).block() == target {
                break (o.0, cy, o.2);
            }
            cy -= 1;
        };
        let rx = self.radius.sample(rnd);
        let ry = self.radius.sample(rnd);
        let rz = self.radius.sample(rnd);
        let max_r = rx.max(ry.max(rz));
        let mut any = false;
        let mut positions = Vec::new();
        manhattan_ordered(center, rx, ry, rz, rx + ry + rz, |p| {
            let d = (p.0 - center.0).abs() + (p.1 - center.1).abs() + (p.2 - center.2).abs();
            if d > max_r {
                return false;
            }
            positions.push(p);
            true
        });
        for p in positions {
            if r.block(p.0, p.1, p.2).block() == target {
                r.set_block(p.0, p.1, p.2, self.state, 3);
                any = true;
            }
        }
        any
    }
}

// ---------------------------------------------------------------- replace single block

pub struct ReplaceSingleBlock {
    targets: Vec<Replacement>,
}

impl ReplaceSingleBlock {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        let a = get(v, "targets")?.as_array().ok_or_else(|| DfError("targets must be a list".into()))?;
        let mut targets = Vec::with_capacity(a.len());
        for t in a {
            targets.push(Replacement { target: RuleTest::parse(l, get(t, "target")?)?, state: l.block_state(get(t, "state")?)? });
        }
        Ok(ReplaceSingleBlock { targets })
    }
}

impl FeatureImpl for ReplaceSingleBlock {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        for t in &self.targets {
            let s = r.block(o.0, o.1, o.2);
            if t.target.test(s, o.1, rnd) {
                r.set_block(o.0, o.1, o.2, t.state, UPDATE_CLIENTS);
                break;
            }
        }
        true
    }
}

// ---------------------------------------------------------------- fill layer

pub struct FillLayer {
    height: i32,
    state: BlockState,
}

impl FillLayer {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        Ok(FillLayer { height: int_in(v, "height", 0, 4064)?, state: l.block_state(get(v, "state")?)? })
    }
}

impl FeatureImpl for FillLayer {
    fn place(&self, r: &mut WorldGenRegion, _rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        for dx in 0..16 {
            for dz in 0..16 {
                let (x, z) = (o.0 + dx, o.2 + dz);
                let y = r.min_y() + self.height;
                if r.block(x, y, z).is_air() {
                    r.set_block(x, y, z, self.state, UPDATE_CLIENTS);
                }
            }
        }
        true
    }
}

// ---------------------------------------------------------------- root system

pub struct RootSystem {
    tree: Arc<PlacedFeature>,
    required_vertical_space: i32,
    level_test_distance: i32,
    max_level_deviation: i32,
    root_radius: i32,
    root_replaceable: BlockList,
    root_state: Arc<Provider>,
    root_attempts: i32,
    root_column_max_height: i32,
    hanging_root_radius: i32,
    hanging_vertical_span: i32,
    hanging_state: Arc<Provider>,
    hanging_attempts: i32,
    allowed_vertical_water: i32,
    allowed_tree_position: BlockPredicate,
}

impl RootSystem {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        Ok(RootSystem {
            tree: l.placed_feature(get(v, "feature")?)?,
            required_vertical_space: int_in(v, "required_vertical_space_for_tree", 1, 64)?,
            level_test_distance: int_in(v, "level_test_distance", 0, 16)?,
            max_level_deviation: int_in(v, "max_level_deviation", 0, 64)?,
            root_radius: int_in(v, "root_radius", 1, 64)?,
            root_replaceable: l.block_list(get(v, "root_replaceable")?)?,
            root_state: l.provider(get(v, "root_state_provider")?)?,
            root_attempts: int_in(v, "root_placement_attempts", 1, 256)?,
            root_column_max_height: int_in(v, "root_column_max_height", 1, 4096)?,
            hanging_root_radius: int_in(v, "hanging_root_radius", 1, 64)?,
            hanging_vertical_span: int_in(v, "hanging_roots_vertical_span", 1, 16)?,
            hanging_state: l.provider(get(v, "hanging_root_state_provider")?)?,
            hanging_attempts: int_in(v, "hanging_root_placement_attempts", 1, 256)?,
            allowed_vertical_water: int_in(v, "allowed_vertical_water_for_tree", 1, 64)?,
            allowed_tree_position: BlockPredicate::parse(l, get(v, "allowed_tree_position")?)?,
        })
    }

    fn space_for_tree(&self, r: &WorldGenRegion, x: i32, y: i32, z: i32) -> bool {
        for i in 1..=self.required_vertical_space {
            let s = r.block(x, y + i, z);
            let allowed = s.is_air() || (i < self.allowed_vertical_water && blocks::fluid_kind(s) == FluidKind::Water);
            if !allowed {
                return false;
            }
        }
        if self.level_test_distance > 0 {
            for ix in 0..4 {
                let (dx, _, dz) = Dir::from_2d(ix).step();
                let (cx, cz) = (x + dx * self.level_test_distance, z + dz * self.level_test_distance);
                let below = r.block(cx, y - self.max_level_deviation, cz);
                let above = r.block(cx, y + self.max_level_deviation, cz);
                if below.is_air() || !above.is_air() {
                    return false;
                }
            }
        }
        true
    }
}

impl FeatureImpl for RootSystem {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        if !r.block(o.0, o.1, o.2).is_air() {
            return false;
        }
        let (x, z) = (o.0, o.2);
        let mut wy = o.1;
        let mut placed_tree = false;
        for y in 0..self.root_column_max_height {
            wy += 1;
            if r.height(Hm::WorldSurface, x, z) < wy {
                break;
            }
            if self.allowed_tree_position.test(r, x, wy, z) && self.space_for_tree(r, x, wy, z) {
                let below = r.block(x, wy - 1, z);
                if blocks::fluid_kind(below) == FluidKind::Lava || !blocks::is_solid(below) {
                    break;
                }
                if self.tree.place(r, rnd, (x, wy, z)) {
                    // placeDirt(origin, origin.y + y)
                    for dy in o.1..o.1 + y {
                        for _ in 0..self.root_attempts {
                            let a = rnd.next_int_bound(self.root_radius);
                            let ox = a - rnd.next_int_bound(self.root_radius);
                            let a = rnd.next_int_bound(self.root_radius);
                            let oz = a - rnd.next_int_bound(self.root_radius);
                            let (px, pz) = (x + ox, z + oz);
                            if self.root_replaceable.contains(r.block(px, dy, pz).block()) {
                                let s = self.root_state.get_state(r, rnd, px, dy, pz);
                                r.set_block(px, dy, pz, s, UPDATE_CLIENTS);
                            }
                        }
                    }
                    placed_tree = true;
                    break;
                }
            }
        }
        if placed_tree {
            for _ in 0..self.hanging_attempts {
                let a = rnd.next_int_bound(self.hanging_root_radius);
                let dx = a - rnd.next_int_bound(self.hanging_root_radius);
                let a = rnd.next_int_bound(self.hanging_vertical_span);
                let dy = a - rnd.next_int_bound(self.hanging_vertical_span);
                let a = rnd.next_int_bound(self.hanging_root_radius);
                let dz = a - rnd.next_int_bound(self.hanging_root_radius);
                let (px, py, pz) = (o.0 + dx, o.1 + dy, o.2 + dz);
                if r.is_empty_block(px, py, pz) {
                    let s = self.hanging_state.get_state(r, rnd, px, py, pz);
                    if can_survive(r, s, px, py, pz) && blocks::is_face_sturdy(r.block(px, py + 1, pz), Dir::Down, Support::Full) {
                        r.set_block(px, py, pz, s, UPDATE_CLIENTS);
                    }
                }
            }
        }
        true
    }
}
