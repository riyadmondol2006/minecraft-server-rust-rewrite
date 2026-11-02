//! vanilla features: huge mushrooms, ice spike (`spike`), iceberg, coral tree / claw,
//! speleothem (pointed dripstone, sulfur spikes), speleothem cluster, large dripstone.

use std::sync::Arc;

use mc_data::{Block, BlockState};
use serde_json::Value;

use super::blocks::{self, Dir, FluidKind, T, blk, random_direction, random_horizontal};
use super::f_patch::shuffle;
use super::other_kinds::FeatureImpl;
use super::predicate::{BlockList, BlockPredicate};
use super::provider::Provider;
use super::{FeatureLoader, PlacedFeature};
use crate::carver::{cos as mth_cos, sin as mth_sin};
use crate::density::DfError;
use crate::density::parse::PResult;
use crate::mth;
use crate::proto::Hm;
use crate::random::Rng;
use crate::region::WorldGenRegion;
use crate::valueprov::{FloatProvider, IntProvider, get, get_f32, get_i32, normal, opt_i32, random_between};

type P = (i32, i32, i32);

/// `Feature.setBlock` = `setBlockAndUpdate` (flags 3).
const UPDATE_ALL: i32 = 3;

fn err<T>(m: impl Into<String>) -> PResult<T> {
    Err(DfError(m.into()))
}

#[inline]
fn st(r: &WorldGenRegion, p: P) -> BlockState {
    r.block(p.0, p.1, p.2)
}

#[inline]
fn add(p: P, d: Dir) -> P {
    let (dx, dy, dz) = d.step();
    (p.0 + dx, p.1 + dy, p.2 + dz)
}

fn int_in(v: &Value, key: &str, min: i32, max: i32) -> PResult<i32> {
    let x = get_i32(v, key)?;
    if x < min || x > max {
        return err(format!("{key}: value {x} outside [{min}, {max}]"));
    }
    Ok(x)
}

fn float_in(v: &Value, key: &str, min: f32, max: f32) -> PResult<f32> {
    let x = get_f32(v, key)?;
    if !(min..=max).contains(&x) {
        return err(format!("{key}: value {x} outside [{min}, {max}]"));
    }
    Ok(x)
}

// ------------------------------------------------------------------------------- huge mushrooms

/// vanilla `HugeBrownMushroomFeature` / `HugeRedMushroomFeature` (`AbstractHugeMushroomFeature`).
pub struct HugeMushroom {
    red: bool,
    cap: Arc<Provider>,
    stem: Arc<Provider>,
    foliage_radius: i32,
    can_place_on: BlockPredicate,
}

impl HugeMushroom {
    pub fn parse(l: &FeatureLoader, v: &Value, red: bool) -> PResult<Self> {
        Ok(HugeMushroom {
            red,
            cap: l.provider(get(v, "cap_provider")?)?,
            stem: l.provider(get(v, "stem_provider")?)?,
            foliage_radius: opt_i32(v, "foliage_radius", 2)?,
            can_place_on: BlockPredicate::parse(l, get(v, "can_place_on")?)?,
        })
    }

    fn radius_for_height(&self, tree_height: i32, leaf_radius: i32, yo: i32) -> i32 {
        if self.red {
            if (yo < tree_height && yo >= tree_height - 3) || yo == tree_height { leaf_radius } else { 0 }
        } else if yo <= 3 {
            0
        } else {
            leaf_radius
        }
    }

    fn place_block(r: &mut WorldGenRegion, p: P, s: BlockState) {
        let cur = st(r, p);
        if cur.is_air() || r.tags().is(cur, T::ReplaceableByMushrooms) {
            r.set_block(p.0, p.1, p.2, s, UPDATE_ALL);
        }
    }

    fn make_cap(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: P, h: i32) {
        let fr = self.foliage_radius;
        let has4 = |s: BlockState| ["west", "east", "north", "south"].iter().all(|p| blocks::has_prop(s, p));
        if self.red {
            for dy in h - 3..=h {
                let radius = if dy < h { fr } else { fr - 1 };
                let center = fr - 2;
                for dx in -radius..=radius {
                    for dz in -radius..=radius {
                        let x_edge = dx == -radius || dx == radius;
                        let z_edge = dz == -radius || dz == radius;
                        if dy >= h || x_edge != z_edge {
                            let mut s = self.cap.get_state(r, rnd, o.0, o.1, o.2);
                            if has4(s) && blocks::has_prop(s, "up") {
                                s = blocks::set_bool(s, "up", dy >= h - 1);
                                s = blocks::set_bool(s, "west", dx < -center);
                                s = blocks::set_bool(s, "east", dx > center);
                                s = blocks::set_bool(s, "north", dz < -center);
                                s = blocks::set_bool(s, "south", dz > center);
                            }
                            Self::place_block(r, (o.0 + dx, o.1 + dy, o.2 + dz), s);
                        }
                    }
                }
            }
        } else {
            for dx in -fr..=fr {
                for dz in -fr..=fr {
                    let (min_x, max_x, min_z, max_z) = (dx == -fr, dx == fr, dz == -fr, dz == fr);
                    let x_edge = min_x || max_x;
                    let z_edge = min_z || max_z;
                    if !x_edge || !z_edge {
                        let west = min_x || (z_edge && dx == 1 - fr);
                        let east = max_x || (z_edge && dx == fr - 1);
                        let north = min_z || (x_edge && dz == 1 - fr);
                        let south = max_z || (x_edge && dz == fr - 1);
                        let mut s = self.cap.get_state(r, rnd, o.0, o.1, o.2);
                        if has4(s) {
                            s = blocks::set_bool(s, "west", west);
                            s = blocks::set_bool(s, "east", east);
                            s = blocks::set_bool(s, "north", north);
                            s = blocks::set_bool(s, "south", south);
                        }
                        Self::place_block(r, (o.0 + dx, o.1 + h, o.2 + dz), s);
                    }
                }
            }
        }
    }
}

impl FeatureImpl for HugeMushroom {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: P) -> bool {
        let mut h = rnd.next_int_bound(3) + 4;
        if rnd.next_int_bound(12) == 0 {
            h *= 2;
        }
        // isValidPosition (red passes -1 as tree height to getTreeRadiusForHeight: trunk column only)
        if !(o.1 > r.min_y() && o.1 + h < r.max_y()) {
            return false;
        }
        if !self.can_place_on.test(r, o.0, o.1 - 1, o.2) {
            return false;
        }
        for dy in 0..=h {
            let radius = self.radius_for_height(-1, self.foliage_radius, dy);
            for dx in -radius..=radius {
                for dz in -radius..=radius {
                    let s = st(r, (o.0 + dx, o.1 + dy, o.2 + dz));
                    if !s.is_air() && !r.tags().is(s, T::Leaves) {
                        return false;
                    }
                }
            }
        }
        self.make_cap(r, rnd, o, h);
        for dy in 0..h {
            let s = self.stem.get_state(r, rnd, o.0, o.1, o.2);
            Self::place_block(r, (o.0, o.1 + dy, o.2), s);
        }
        true
    }
}

// ------------------------------------------------------------------------------- ice spike

/// vanilla `SpikeFeature`.
pub struct Spike {
    state: BlockState,
    can_place_on: BlockPredicate,
    can_replace: BlockPredicate,
}

impl Spike {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        Ok(Spike {
            state: l.block_state(get(v, "state")?)?,
            can_place_on: BlockPredicate::parse(l, get(v, "can_place_on")?)?,
            can_replace: BlockPredicate::parse(l, get(v, "can_replace")?)?,
        })
    }
}

impl FeatureImpl for Spike {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: P) -> bool {
        let mut o = o;
        while r.is_empty_block(o.0, o.1, o.2) && o.1 > r.min_y() + 2 {
            o.1 -= 1;
        }
        if !self.can_place_on.test(r, o.0, o.1, o.2) {
            return false;
        }
        o.1 += rnd.next_int_bound(4);
        let height = rnd.next_int_bound(4) + 7;
        let width = height / 4 + rnd.next_int_bound(2);
        if width > 1 && rnd.next_int_bound(60) == 0 {
            o.1 += 10 + rnd.next_int_bound(30);
        }
        for y_off in 0..height {
            let scale = (1.0f32 - y_off as f32 / height as f32) * width as f32;
            let nw = mth::ceil_f(scale);
            for xo in -nw..=nw {
                let dx = xo.abs() as f32 - 0.25f32;
                for zo in -nw..=nw {
                    let dz = zo.abs() as f32 - 0.25f32;
                    // Java `!(a > b)` (kept for NaN semantics)
                    #[allow(clippy::neg_cmp_op_on_partial_ord)]
                    let inside = (xo == 0 && zo == 0) || !(dx * dx + dz * dz > scale * scale);
                    if !inside {
                        continue;
                    }
                    let edge = xo == -nw || xo == nw || zo == -nw || zo == nw;
                    if edge && rnd.next_float() > 0.75f32 {
                        continue;
                    }
                    let p = (o.0 + xo, o.1 + y_off, o.2 + zo);
                    if st(r, p).is_air() || self.can_replace.test(r, p.0, p.1, p.2) {
                        r.set_block(p.0, p.1, p.2, self.state, UPDATE_ALL);
                    }
                    if y_off != 0 && nw > 1 {
                        let n = (o.0 + xo, o.1 - y_off, o.2 + zo);
                        if st(r, n).is_air() || self.can_replace.test(r, n.0, n.1, n.2) {
                            r.set_block(n.0, n.1, n.2, self.state, UPDATE_ALL);
                        }
                    }
                }
            }
        }
        let pillar = (width - 1).clamp(0, 1);
        for xo in -pillar..=pillar {
            for zo in -pillar..=pillar {
                let mut c = (o.0 + xo, o.1 - 1, o.2 + zo);
                let mut run = 50;
                if xo.abs() == 1 && zo.abs() == 1 {
                    run = rnd.next_int_bound(5);
                }
                while c.1 > 50 {
                    let s = st(r, c);
                    if !s.is_air() && !self.can_replace.test(r, c.0, c.1, c.2) && s != self.state {
                        break;
                    }
                    r.set_block(c.0, c.1, c.2, self.state, UPDATE_ALL);
                    c.1 -= 1;
                    run -= 1;
                    if run <= 0 {
                        c.1 -= rnd.next_int_bound(5) + 1;
                        run = rnd.next_int_bound(5);
                    }
                }
            }
        }
        true
    }
}

// ------------------------------------------------------------------------------- iceberg

/// vanilla `IcebergFeature`.
pub struct Iceberg {
    state: BlockState,
}

impl Iceberg {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        Ok(Iceberg { state: l.block_state(get(v, "state")?)? })
    }
}

fn is_iceberg_state(s: BlockState) -> bool {
    let b = blk();
    let k = s.block();
    k == b.packed_ice || k == b.snow_block || k == b.blue_ice
}

fn signed_distance_ellipse(xo: i32, zo: i32, origin: (i32, i32), a: i32, c: i32, angle: f64) -> f64 {
    let dx = (xo - origin.0) as f64;
    let dz = (zo - origin.1) as f64;
    let u = (dx * angle.cos() - dz * angle.sin()) / a as f64;
    let v = (dx * angle.sin() + dz * angle.cos()) / c as f64;
    u * u + v * v - 1.0
}

fn signed_distance_circle(xo: i32, zo: i32, radius: i32, rnd: &mut dyn Rng) -> f64 {
    let off = 10.0f32 * mth::clamp_f(rnd.next_float(), 0.2, 0.8) / radius as f32;
    off as f64 + (xo as f64 * xo as f64) + (zo as f64 * zo as f64) - (radius as f64 * radius as f64)
}

fn radius_round(rnd: &mut dyn Rng, y_off: i32, height: i32, width: i32) -> i32 {
    let k = 3.5f32 - rnd.next_float();
    let mut scale = (1.0f32 - (y_off as f64 * y_off as f64) as f32 / (height as f32 * k)) * width as f32;
    if height > 15 + rnd.next_int_bound(5) {
        let t = if y_off < 3 + rnd.next_int_bound(6) { y_off / 2 } else { y_off };
        scale = (1.0f32 - t as f32 / (height as f32 * k * 0.4f32)) * width as f32;
    }
    mth::ceil_f(scale / 2.0f32)
}

fn radius_ellipse(y_off: i32, height: i32, width: i32) -> i32 {
    let scale = (1.0f32 - (y_off as f64 * y_off as f64) as f32 / (height as f32 * 1.0f32)) * width as f32;
    mth::ceil_f(scale / 2.0f32)
}

fn radius_steep(rnd: &mut dyn Rng, y_off: i32, height: i32, width: i32) -> i32 {
    let k = 1.0f32 + rnd.next_float() / 2.0f32;
    let scale = (1.0f32 - y_off as f32 / (height as f32 * k)) * width as f32;
    mth::ceil_f(scale / 2.0f32)
}

impl Iceberg {
    #[allow(clippy::too_many_arguments)]
    fn generate_block(
        &self,
        r: &mut WorldGenRegion,
        rnd: &mut dyn Rng,
        origin: P,
        height: i32,
        xo: i32,
        y_off: i32,
        zo: i32,
        radius: i32,
        a: i32,
        ellipse: bool,
        c: i32,
        angle: f64,
        snow_on_top: bool,
    ) {
        let d = if ellipse {
            let mut cc = c;
            if y_off > 0 && height - y_off <= 3 {
                cc = c - (4 - (height - y_off));
            }
            signed_distance_ellipse(xo, zo, (0, 0), a, cc, angle)
        } else {
            signed_distance_circle(xo, zo, radius, rnd)
        };
        if d < 0.0 {
            let p = (origin.0 + xo, origin.1 + y_off, origin.2 + zo);
            let compare = if ellipse { -0.5 } else { (-6 - rnd.next_int_bound(3)) as f64 };
            if d > compare && rnd.next_double() > 0.9 {
                return;
            }
            self.set_iceberg_block(r, rnd, p, height - y_off, height, ellipse, snow_on_top);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn set_iceberg_block(
        &self,
        r: &mut WorldGenRegion,
        rnd: &mut dyn Rng,
        p: P,
        h_diff: i32,
        height: i32,
        ellipse: bool,
        snow_on_top: bool,
    ) {
        let b = blk();
        let state = st(r, p);
        let s = state.block();
        if state.is_air() || s == b.snow_block || s == b.ice || s == b.water {
            let randomness = !ellipse || rnd.next_double() > 0.05;
            let divisor = if ellipse { 3 } else { 2 };
            let snow = snow_on_top
                && s != b.water
                && (h_diff as f64) <= (rnd.next_int_bound(1.max(height / divisor)) as f64) + height as f64 * 0.6
                && randomness;
            let v = if snow { b.snow_block.default_state() } else { self.state };
            r.set_block(p.0, p.1, p.2, v, UPDATE_ALL);
        }
    }

    fn smooth(r: &mut WorldGenRegion, origin: P, width: i32, height: i32, ellipse: bool, ellipse_a: i32) {
        let b = blk();
        let a = if ellipse { ellipse_a } else { width / 2 };
        for x in -a..=a {
            for z in -a..=a {
                for y_off in 0..=height {
                    let p = (origin.0 + x, origin.1 + y_off, origin.2 + z);
                    let s = st(r, p);
                    if is_iceberg_state(s) || s.block() == b.snow {
                        if st(r, (p.0, p.1 - 1, p.2)).is_air() {
                            r.set_block(p.0, p.1, p.2, BlockState::AIR, UPDATE_ALL);
                            r.set_block(p.0, p.1 + 1, p.2, BlockState::AIR, UPDATE_ALL);
                        } else if is_iceberg_state(s) {
                            let sides = [add(p, Dir::West), add(p, Dir::East), add(p, Dir::North), add(p, Dir::South)];
                            let counter = sides.iter().filter(|q| !is_iceberg_state(st(r, **q))).count();
                            if counter >= 3 {
                                r.set_block(p.0, p.1, p.2, BlockState::AIR, UPDATE_ALL);
                            }
                        }
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn carve(
        r: &mut WorldGenRegion,
        radius: i32,
        y_off: i32,
        origin: P,
        under_water: bool,
        angle: f64,
        local: (i32, i32),
        ellipse_a: i32,
        ellipse_c: i32,
    ) {
        let b = blk();
        let a = radius + 1 + ellipse_a / 3;
        let c = (radius - 3).min(3) + ellipse_c / 2 - 1;
        for xo in -a..a {
            for zo in -a..a {
                if signed_distance_ellipse(xo, zo, local, a, c, angle) < 0.0 {
                    let p = (origin.0 + xo, origin.1 + y_off, origin.2 + zo);
                    let s = st(r, p);
                    if is_iceberg_state(s) || s.block() == b.snow_block {
                        if under_water {
                            r.set_block(p.0, p.1, p.2, b.water.default_state(), UPDATE_ALL);
                        } else {
                            r.set_block(p.0, p.1, p.2, BlockState::AIR, UPDATE_ALL);
                            if st(r, (p.0, p.1 + 1, p.2)).block() == b.snow {
                                r.set_block(p.0, p.1 + 1, p.2, BlockState::AIR, UPDATE_ALL);
                            }
                        }
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn cut_out(
        r: &mut WorldGenRegion,
        rnd: &mut dyn Rng,
        width: i32,
        height: i32,
        origin: P,
        ellipse: bool,
        ellipse_a: i32,
        angle: f64,
        ellipse_c: i32,
    ) {
        let sx = if rnd.next_bool() { -1 } else { 1 };
        let sz = if rnd.next_bool() { -1 } else { 1 };
        let mut x_off = rnd.next_int_bound((width / 2 - 2).max(1));
        if rnd.next_bool() {
            x_off = width / 2 + 1 - rnd.next_int_bound((width - width / 2 - 1).max(1));
        }
        let mut z_off = rnd.next_int_bound((width / 2 - 2).max(1));
        if rnd.next_bool() {
            z_off = width / 2 + 1 - rnd.next_int_bound((width - width / 2 - 1).max(1));
        }
        if ellipse {
            x_off = rnd.next_int_bound((ellipse_a - 5).max(1));
            z_off = x_off;
        }
        let local = (sx * x_off, sz * z_off);
        let ang = if ellipse { angle + std::f64::consts::FRAC_PI_2 } else { rnd.next_double() * 2.0 * std::f64::consts::PI };
        for y_off in 0..height - 3 {
            let radius = radius_round(rnd, y_off, height, width);
            Self::carve(r, radius, y_off, origin, false, ang, local, ellipse_a, ellipse_c);
        }
        let mut y_off = -1;
        while y_off > -height + rnd.next_int_bound(5) {
            let radius = radius_steep(rnd, -y_off, height, width);
            Self::carve(r, radius, y_off, origin, true, ang, local, ellipse_a, ellipse_c);
            y_off -= 1;
        }
    }
}

impl FeatureImpl for Iceberg {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: P) -> bool {
        let origin = (o.0, r.sea_level(), o.2);
        let snow_on_top = rnd.next_double() > 0.7;
        let shape_angle = rnd.next_double() * 2.0 * std::f64::consts::PI;
        let ellipse_a = 11 - rnd.next_int_bound(5);
        let ellipse_c = 3 + rnd.next_int_bound(3);
        let ellipse = rnd.next_double() > 0.7;
        let mut over = if ellipse { rnd.next_int_bound(6) + 6 } else { rnd.next_int_bound(15) + 3 };
        if !ellipse && rnd.next_double() > 0.9 {
            over += rnd.next_int_bound(19) + 7;
        }
        let under = (over + rnd.next_int_bound(11)).min(18);
        let width = (over + rnd.next_int_bound(7) - rnd.next_int_bound(5)).min(11);
        let a = if ellipse { ellipse_a } else { 11 };
        for xo in -a..a {
            for zo in -a..a {
                for y_off in 0..over {
                    let radius = if ellipse { radius_ellipse(y_off, over, width) } else { radius_round(rnd, y_off, over, width) };
                    if ellipse || xo < radius {
                        self.generate_block(r, rnd, origin, over, xo, y_off, zo, radius, a, ellipse, ellipse_c, shape_angle, snow_on_top);
                    }
                }
            }
        }
        Self::smooth(r, origin, width, over, ellipse, ellipse_a);
        for xo in -a..a {
            for zo in -a..a {
                let mut y = -1;
                while y > -under {
                    let new_a =
                        if ellipse { mth::ceil_f(a as f32 * (1.0f32 - (y as f64 * y as f64) as f32 / (under as f32 * 8.0f32))) } else { a };
                    let radius = radius_steep(rnd, -y, under, width);
                    if xo < radius {
                        self.generate_block(r, rnd, origin, under, xo, y, zo, radius, new_a, ellipse, ellipse_c, shape_angle, snow_on_top);
                    }
                    y -= 1;
                }
            }
        }
        let cut = if ellipse { rnd.next_double() > 0.1 } else { rnd.next_double() > 0.7 };
        if cut {
            Self::cut_out(r, rnd, width, over, origin, ellipse, ellipse_a, shape_angle, ellipse_c);
        }
        true
    }
}

// ------------------------------------------------------------------------------- coral

/// vanilla `CoralTreeFeature` (26.3: segments are placed by a nested placed feature).
pub struct CoralTree(Arc<PlacedFeature>);
/// vanilla `CoralClawFeature`.
pub struct CoralClaw(Arc<PlacedFeature>);

impl CoralTree {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        Ok(CoralTree(l.placed_feature(get(v, "feature")?)?))
    }
}

impl CoralClaw {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        Ok(CoralClaw(l.placed_feature(get(v, "feature")?)?))
    }
}

impl FeatureImpl for CoralTree {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: P) -> bool {
        let mut p = o;
        let trunk = rnd.next_int_bound(3) + 1;
        for _ in 0..trunk {
            if !self.0.place(r, rnd, p) {
                return true;
            }
            p.1 += 1;
        }
        let top = p;
        let n = rnd.next_int_bound(3) + 2;
        let mut dirs = Dir::HORIZONTAL;
        shuffle(&mut dirs, rnd);
        for &d in dirs.iter().take(n as usize) {
            p = add(top, d);
            let branch_height = rnd.next_int_bound(5) + 2;
            let mut seg = 0;
            let mut j = 0;
            while j < branch_height && self.0.place(r, rnd, p) {
                seg += 1;
                p.1 += 1;
                if j == 0 || (seg >= 2 && rnd.next_float() < 0.25) {
                    p = add(p, d);
                    seg = 0;
                }
                j += 1;
            }
        }
        true
    }
}

impl FeatureImpl for CoralClaw {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: P) -> bool {
        if !self.0.place(r, rnd, o) {
            return false;
        }
        let claw = random_horizontal(rnd);
        let n = rnd.next_int_bound(2) + 2;
        let mut dirs = [claw, claw.clockwise(), claw.counter_clockwise()];
        shuffle(&mut dirs, rnd);
        for &branch in dirs.iter().take(n as usize) {
            let mut p = o;
            let sideways = rnd.next_int_bound(2) + 1;
            p = add(p, branch);
            let (segment, inway) = if branch == claw {
                (claw, rnd.next_int_bound(3) + 2)
            } else {
                p.1 += 1;
                let opts = [branch, Dir::Up];
                let seg = opts[rnd.next_int_bound(2) as usize];
                (seg, rnd.next_int_bound(3) + 3)
            };
            let mut i = 0;
            while i < sideways && self.0.place(r, rnd, p) {
                p = add(p, segment);
                i += 1;
            }
            p = add(p, segment.opposite());
            p.1 += 1;
            for _ in 0..inway {
                p = add(p, claw);
                if !self.0.place(r, rnd, p) {
                    break;
                }
                if rnd.next_float() < 0.25 {
                    p.1 += 1;
                }
            }
        }
        true
    }
}

// ------------------------------------------------------------------------------- speleothems

/// vanilla `Column` (only what the speleothem features need).
#[derive(Clone, Copy, Debug)]
struct Column {
    floor: Option<i32>,
    ceiling: Option<i32>,
}

impl Column {
    fn height(&self) -> Option<i32> {
        match (self.floor, self.ceiling) {
            (Some(f), Some(c)) => Some(c - f - 1),
            _ => None,
        }
    }

    /// vanilla `Column.scan(level, pos, searchRange, insideColumn, validEdge)`.
    fn scan(
        r: &WorldGenRegion,
        p: P,
        range: i32,
        inside: impl Fn(BlockState) -> bool,
        edge: impl Fn(BlockState) -> bool,
    ) -> Option<Column> {
        if !inside(st(r, p)) {
            return None;
        }
        let dir_scan = |d: i32| {
            let mut y = p.1;
            let mut i = 1;
            while i < range && inside(st(r, (p.0, y, p.2))) {
                y += d;
                i += 1;
            }
            if edge(st(r, (p.0, y, p.2))) { Some(y) } else { None }
        };
        let ceiling = dir_scan(1);
        let floor = dir_scan(-1);
        Some(Column { floor, ceiling })
    }
}

fn is_empty_or_water(s: BlockState) -> bool {
    s.is_air() || s.block() == blk().water
}

fn is_neither_empty_nor_water(s: BlockState) -> bool {
    !s.is_air() && s.block() != blk().water
}

fn is_empty_or_water_or_lava(s: BlockState) -> bool {
    s.is_air() || s.block() == blk().water || s.block() == blk().lava
}

fn is_base(s: BlockState, base: Block, replaceable: &BlockList) -> bool {
    s.block() == base || replaceable.contains(s.block())
}

/// `SpeleothemUtils.getSpeleothemHeight` (uses `Math.pow` / `Math.log`).
fn speleothem_height(xz_dist: f64, radius: f64, scale: f64, bluntness: f64) -> f64 {
    let d = if xz_dist < bluntness { bluntness } else { xz_dist };
    let r = d / radius * 0.384;
    let part1 = 0.75 * r.powf(1.3333333333333333);
    let part2 = r.powf(0.6666666666666666);
    let part3 = 0.3333333333333333 * r.ln();
    let h = (scale * (part1 - part2 - part3)).max(0.0);
    h / 0.384 * radius
}

fn circle_mostly_embedded(r: &WorldGenRegion, c: P, xz_radius: i32) -> bool {
    if is_empty_or_water_or_lava(st(r, c)) {
        return false;
    }
    let inc = 6.0f32 / xz_radius as f32;
    let mut angle = 0.0f32;
    let limit = (std::f64::consts::PI * 2.0) as f32;
    while angle < limit {
        let dx = (mth_cos(angle as f64) * xz_radius as f32) as i32;
        let dz = (mth_sin(angle as f64) * xz_radius as f32) as i32;
        if is_empty_or_water_or_lava(st(r, (c.0 + dx, c.1, c.2 + dz))) {
            return false;
        }
        angle += inc;
    }
    true
}

fn pointed(block: Block, dir: Dir, thickness: &str) -> BlockState {
    let s = blocks::set(block.default_state(), "vertical_direction", if dir == Dir::Up { "up" } else { "down" });
    blocks::set(s, "thickness", thickness)
}

/// `SpeleothemUtils.growSpeleothem`.
#[allow(clippy::too_many_arguments)]
fn grow_speleothem(
    r: &mut WorldGenRegion,
    start: P,
    tip: Dir,
    height: i32,
    merged: bool,
    base: Block,
    pointed_block: Block,
    replaceable: &BlockList,
) {
    if !is_base(st(r, add(start, tip.opposite())), base, replaceable) {
        return;
    }
    let mut column: Vec<BlockState> = Vec::new();
    if height >= 3 {
        column.push(pointed(pointed_block, tip, "base"));
        for _ in 0..height - 3 {
            column.push(pointed(pointed_block, tip, "middle"));
        }
    }
    if height >= 2 {
        column.push(pointed(pointed_block, tip, "frustum"));
    }
    if height >= 1 {
        column.push(pointed(pointed_block, tip, if merged { "tip_merge" } else { "tip" }));
    }
    let mut p = start;
    for mut s in column {
        if s.block() == pointed_block {
            s = blocks::set_bool(s, "waterlogged", blocks::fluid_kind(st(r, p)) == FluidKind::Water);
        }
        r.set_block(p.0, p.1, p.2, s, 2);
        p = add(p, tip);
    }
}

fn place_base_if_possible(r: &mut WorldGenRegion, p: P, base: Block, replaceable: &BlockList) -> bool {
    if replaceable.contains(st(r, p).block()) {
        r.set_block(p.0, p.1, p.2, base.default_state(), 2);
        true
    } else {
        false
    }
}

/// vanilla `SpeleothemFeature` (pointed dripstone / sulfur spike).
pub struct Speleothem {
    base: Block,
    pointed: Block,
    replaceable: BlockList,
    taller: f32,
    directional: f32,
    spread2: f32,
    spread3: f32,
}

impl Speleothem {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        let f = |k: &str, default: f32| -> PResult<f32> {
            match v.get(k) {
                Some(_) => float_in(v, k, 0.0, 1.0),
                None => Ok(default),
            }
        };
        Ok(Speleothem {
            base: l.block_state(get(v, "base_block")?)?.block(),
            pointed: l.block_state(get(v, "pointed_block")?)?.block(),
            replaceable: l.block_list(get(v, "replaceable_blocks")?)?,
            taller: f("chance_of_taller_generation", 0.2)?,
            directional: f("chance_of_directional_spread", 0.7)?,
            spread2: f("chance_of_spread_radius2", 0.5)?,
            spread3: f("chance_of_spread_radius3", 0.5)?,
        })
    }
}

impl FeatureImpl for Speleothem {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: P) -> bool {
        let above = is_base(st(r, (o.0, o.1 + 1, o.2)), self.base, &self.replaceable);
        let below = is_base(st(r, (o.0, o.1 - 1, o.2)), self.base, &self.replaceable);
        let tip = if above && below {
            if rnd.next_bool() { Dir::Down } else { Dir::Up }
        } else if above {
            Dir::Down
        } else if below {
            Dir::Up
        } else {
            return false;
        };
        let root = add(o, tip.opposite());
        place_base_if_possible(r, root, self.base, &self.replaceable);
        for d in Dir::HORIZONTAL {
            if rnd.next_float() > self.directional {
                continue;
            }
            let p1 = add(root, d);
            place_base_if_possible(r, p1, self.base, &self.replaceable);
            if rnd.next_float() > self.spread2 {
                continue;
            }
            let p2 = add(p1, random_direction(rnd));
            place_base_if_possible(r, p2, self.base, &self.replaceable);
            if rnd.next_float() > self.spread3 {
                continue;
            }
            let p3 = add(p2, random_direction(rnd));
            place_base_if_possible(r, p3, self.base, &self.replaceable);
        }
        let height = if rnd.next_float() < self.taller && is_empty_or_water(st(r, add(o, tip))) { 2 } else { 1 };
        grow_speleothem(r, o, tip, height, false, self.base, self.pointed, &self.replaceable);
        true
    }
}

/// vanilla `SpeleothemClusterFeature`.
pub struct SpeleothemCluster {
    base: Block,
    pointed: Block,
    replaceable: BlockList,
    search_range: i32,
    height: IntProvider,
    radius: IntProvider,
    max_height_diff: i32,
    height_deviation: i32,
    layer_thickness: IntProvider,
    density: FloatProvider,
    wetness: FloatProvider,
    chance_at_max_distance: f32,
    max_distance_from_edge: i32,
    max_distance_from_center: i32,
}

impl SpeleothemCluster {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        Ok(SpeleothemCluster {
            base: l.block_state(get(v, "base_block")?)?.block(),
            pointed: l.block_state(get(v, "pointed_block")?)?.block(),
            replaceable: l.block_list(get(v, "replaceable_blocks")?)?,
            search_range: int_in(v, "floor_to_ceiling_search_range", 1, 512)?,
            height: IntProvider::parse_range(get(v, "height")?, 1, 128)?,
            radius: IntProvider::parse_range(get(v, "radius")?, 1, 128)?,
            max_height_diff: int_in(v, "max_stalagmite_stalactite_height_diff", 0, 64)?,
            height_deviation: int_in(v, "height_deviation", 1, 64)?,
            layer_thickness: IntProvider::parse_range(get(v, "speleothem_block_layer_thickness")?, 0, 128)?,
            density: FloatProvider::parse_range(get(v, "density")?, 0.0, 2.0)?,
            wetness: FloatProvider::parse_range(get(v, "wetness")?, 0.0, 2.0)?,
            chance_at_max_distance: float_in(v, "chance_of_speleothem_at_max_distance_from_center", 0.0, 1.0)?,
            max_distance_from_edge: int_in(v, "max_distance_from_edge_affecting_chance_of_speleothem", 1, 64)?,
            max_distance_from_center: int_in(v, "max_distance_from_center_affecting_height_bias", 1, 64)?,
        })
    }

    fn speleothem_height(&self, rnd: &mut dyn Rng, dx: i32, dz: i32, density: f32, max_height: i32) -> i32 {
        if rnd.next_float() > density {
            return 0;
        }
        let dist = dx.abs() + dz.abs();
        let mean = mth::clamped_map_d(dist as f64, 0.0, self.max_distance_from_center as f64, max_height as f64 / 2.0, 0.0) as f32;
        // ClampedNormalFloat.sample(random, mean, deviation, 0, maxHeight)
        let v = mth::clamp_f(normal(rnd, mean, self.height_deviation as f32), 0.0, max_height as f32);
        v as i32
    }

    fn can_be_adjacent_to_water(r: &WorldGenRegion, p: P) -> bool {
        let s = st(r, p);
        r.tags().is(s, T::BaseStoneOverworld) || blocks::fluid_kind(s) == FluidKind::Water
    }

    fn can_place_pool(&self, r: &WorldGenRegion, p: P) -> bool {
        let s = st(r, p).block();
        if s == blk().water || s == self.base || s == self.pointed {
            return false;
        }
        if blocks::fluid_kind(st(r, (p.0, p.1 + 1, p.2))) == FluidKind::Water {
            return false;
        }
        Dir::HORIZONTAL.iter().all(|d| Self::can_be_adjacent_to_water(r, add(p, *d)))
            && Self::can_be_adjacent_to_water(r, (p.0, p.1 - 1, p.2))
    }

    fn replace_with_base(&self, r: &mut WorldGenRegion, first: P, max: i32, d: Dir) {
        let mut p = first;
        for _ in 0..max {
            if !place_base_if_possible(r, p, self.base, &self.replaceable) {
                return;
            }
            p = add(p, d);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn place_column(
        &self,
        r: &mut WorldGenRegion,
        rnd: &mut dyn Rng,
        p: P,
        dx: i32,
        dz: i32,
        wet: f32,
        chance: f64,
        cluster_height: i32,
        density: f32,
    ) {
        let Some(base_col) = Column::scan(r, p, self.search_range, is_empty_or_water, is_neither_empty_nor_water) else { return };
        let ceiling = base_col.ceiling;
        let base_floor = base_col.floor;
        if ceiling.is_none() && base_floor.is_none() {
            return;
        }
        let want_pool = rnd.next_float() < wet;
        let column = match base_floor {
            Some(bf) if want_pool && self.can_place_pool(r, (p.0, bf, p.2)) => {
                r.set_block(p.0, bf, p.2, blk().water.default_state(), 2);
                Column { floor: Some(bf - 1), ceiling }
            }
            _ => base_col,
        };
        let floor = column.floor;
        let lava = blk().lava;
        let want_stalactite = rnd.next_double() < chance;
        let stalactite = match ceiling {
            Some(c) if want_stalactite && st(r, (p.0, c, p.2)).block() != lava => {
                let t = self.layer_thickness.sample(rnd);
                self.replace_with_base(r, (p.0, c, p.2), t, Dir::Up);
                let max_h = match floor {
                    Some(f) => cluster_height.min(c - f),
                    None => cluster_height,
                };
                self.speleothem_height(rnd, dx, dz, density, max_h)
            }
            _ => 0,
        };
        let want_stalagmite = rnd.next_double() < chance;
        let stalagmite = match floor {
            Some(f) if want_stalagmite && st(r, (p.0, f, p.2)).block() != lava => {
                let t = self.layer_thickness.sample(rnd);
                self.replace_with_base(r, (p.0, f, p.2), t, Dir::Down);
                if ceiling.is_some() {
                    0.max(stalactite + rnd.next_int_between_inclusive(-self.max_height_diff, self.max_height_diff))
                } else {
                    self.speleothem_height(rnd, dx, dz, density, cluster_height)
                }
            }
            _ => 0,
        };
        let (act_tite, act_mite) = match (ceiling, floor) {
            (Some(c), Some(f)) if c - stalactite <= f + stalagmite => {
                let lowest_bottom = (c - stalactite).max(f + 1);
                let highest_top = (f + stalagmite).min(c - 1);
                let bottom = rnd.next_int_between_inclusive(lowest_bottom, highest_top + 1);
                let top = bottom - 1;
                (c - bottom, top - f)
            }
            _ => (stalactite, stalagmite),
        };
        let merge = rnd.next_bool() && act_tite > 0 && act_mite > 0 && column.height().is_some_and(|h| act_tite + act_mite == h);
        if let Some(c) = ceiling {
            grow_speleothem(r, (p.0, c - 1, p.2), Dir::Down, act_tite, merge, self.base, self.pointed, &self.replaceable);
        }
        if let Some(f) = floor {
            grow_speleothem(r, (p.0, f + 1, p.2), Dir::Up, act_mite, merge, self.base, self.pointed, &self.replaceable);
        }
    }
}

impl FeatureImpl for SpeleothemCluster {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: P) -> bool {
        if !is_empty_or_water(st(r, o)) {
            return false;
        }
        let height = self.height.sample(rnd);
        let wet = self.wetness.sample(rnd);
        let density = self.density.sample(rnd);
        let xr = self.radius.sample(rnd);
        let zr = self.radius.sample(rnd);
        for dx in -xr..=xr {
            for dz in -zr..=zr {
                let from_edge = (xr - dx.abs()).min(zr - dz.abs());
                // Mth.clampedMap(float...) (float arithmetic)
                let t = (from_edge as f32 - 0.0f32) / (self.max_distance_from_edge as f32 - 0.0f32);
                let chance = if t < 0.0 {
                    self.chance_at_max_distance
                } else if t > 1.0 {
                    1.0f32
                } else {
                    self.chance_at_max_distance + t * (1.0f32 - self.chance_at_max_distance)
                };
                self.place_column(r, rnd, (o.0 + dx, o.1, o.2 + dz), dx, dz, wet, chance as f64, height, density);
            }
        }
        true
    }
}

/// vanilla `LargeDripstoneFeature`.
pub struct LargeDripstone {
    replaceable: BlockList,
    search_range: i32,
    column_radius: IntProvider,
    height_scale: FloatProvider,
    max_ratio: f32,
    stalactite_bluntness: FloatProvider,
    stalagmite_bluntness: FloatProvider,
    wind_speed: FloatProvider,
    min_radius_for_wind: i32,
    min_bluntness_for_wind: f32,
}

impl LargeDripstone {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        Ok(LargeDripstone {
            replaceable: l.block_list(get(v, "replaceable_blocks")?)?,
            search_range: if v.get("floor_to_ceiling_search_range").is_some() {
                int_in(v, "floor_to_ceiling_search_range", 1, 512)?
            } else {
                30
            },
            column_radius: IntProvider::parse_range(get(v, "column_radius")?, 1, 16)?,
            height_scale: FloatProvider::parse_range(get(v, "height_scale")?, 0.0, 20.0)?,
            max_ratio: float_in(v, "max_column_radius_to_cave_height_ratio", 0.1, 1.0)?,
            stalactite_bluntness: FloatProvider::parse_range(get(v, "stalactite_bluntness")?, 0.1, 10.0)?,
            stalagmite_bluntness: FloatProvider::parse_range(get(v, "stalagmite_bluntness")?, 0.1, 10.0)?,
            wind_speed: FloatProvider::parse_range(get(v, "wind_speed")?, 0.0, 2.0)?,
            min_radius_for_wind: int_in(v, "min_radius_for_wind", 0, 100)?,
            min_bluntness_for_wind: float_in(v, "min_bluntness_for_wind", 0.0, 5.0)?,
        })
    }
}

struct Wind {
    origin_y: i32,
    speed: Option<(f64, f64)>,
    max_offset: i32,
}

impl Wind {
    fn offset(&self, p: P) -> P {
        let Some((wx, wz)) = self.speed else { return p };
        let dy = (self.origin_y - p.1) as f64;
        let dx = mth::clamp_i((wx * dy).floor() as i32, -self.max_offset, self.max_offset);
        let dz = mth::clamp_i((wz * dy).floor() as i32, -self.max_offset, self.max_offset);
        (p.0 + dx, p.1, p.2 + dz)
    }
}

struct Drip {
    root: P,
    up: bool,
    radius: i32,
    bluntness: f64,
    scale: f64,
}

impl Drip {
    fn height_at(&self, check_radius: f32) -> i32 {
        speleothem_height(check_radius as f64, self.radius as f64, self.scale, self.bluntness) as i32
    }

    fn settle(&mut self, r: &WorldGenRegion, wind: &Wind) -> bool {
        while self.radius > 1 {
            let mut root = self.root;
            let tries = 10.min(self.height_at(0.0));
            for _ in 0..tries {
                if st(r, root).block() == blk().lava {
                    return false;
                }
                if circle_mostly_embedded(r, wind.offset(root), self.radius) {
                    self.root = root;
                    return true;
                }
                root.1 += if self.up { -1 } else { 1 };
            }
            self.radius /= 2;
        }
        false
    }

    fn place_blocks(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, wind: &Wind) {
        let dripstone = blk().dripstone_block.default_state();
        for dx in -self.radius..=self.radius {
            for dz in -self.radius..=self.radius {
                let cr = ((dx * dx + dz * dz) as f32).sqrt();
                if cr > self.radius as f32 {
                    continue;
                }
                let mut height = self.height_at(cr);
                if height <= 0 {
                    continue;
                }
                if (rnd.next_float() as f64) < 0.2 {
                    height = (height as f32 * random_between(rnd, 0.8, 1.0)) as i32;
                }
                let mut p = (self.root.0 + dx, self.root.1, self.root.2 + dz);
                let mut out_of_stone = false;
                let max_y = if self.up { r.height(Hm::WorldSurfaceWg, p.0, p.2) } else { i32::MAX };
                let mut i = 0;
                while i < height && p.1 < max_y {
                    let w = wind.offset(p);
                    let s = st(r, w);
                    if is_empty_or_water_or_lava(s) {
                        out_of_stone = true;
                        r.set_block(w.0, w.1, w.2, dripstone, 2);
                    } else if out_of_stone && r.tags().is(s, T::BaseStoneOverworld) {
                        break;
                    }
                    p.1 += if self.up { 1 } else { -1 };
                    i += 1;
                }
            }
        }
    }

    fn suitable_for_wind(&self, min_radius: i32, min_bluntness: f32) -> bool {
        self.radius >= min_radius && self.bluntness >= min_bluntness as f64
    }
}

impl FeatureImpl for LargeDripstone {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: P) -> bool {
        if !is_empty_or_water(st(r, o)) {
            return false;
        }
        let dripstone = blk().dripstone_block;
        let lava = blk().lava;
        let Some(col) =
            Column::scan(r, o, self.search_range, is_empty_or_water, |s| is_base(s, dripstone, &self.replaceable) || s.block() == lava)
        else {
            return false;
        };
        let (Some(floor), Some(ceiling)) = (col.floor, col.ceiling) else { return false };
        let col_height = ceiling - floor - 1;
        if col_height < 4 {
            return false;
        }
        let by_height = (col_height as f32 * self.max_ratio) as i32;
        let max_radius = mth::clamp_i(by_height, self.column_radius.min_inclusive(), self.column_radius.max_inclusive());
        let radius = rnd.next_int_between_inclusive(self.column_radius.min_inclusive(), max_radius);
        let mut tite = Drip {
            root: (o.0, ceiling - 1, o.2),
            up: false,
            radius,
            bluntness: self.stalactite_bluntness.sample(rnd) as f64,
            scale: self.height_scale.sample(rnd) as f64,
        };
        let mut mite = Drip {
            root: (o.0, floor + 1, o.2),
            up: true,
            radius,
            bluntness: self.stalagmite_bluntness.sample(rnd) as f64,
            scale: self.height_scale.sample(rnd) as f64,
        };
        let wind = if tite.suitable_for_wind(self.min_radius_for_wind, self.min_bluntness_for_wind)
            && mite.suitable_for_wind(self.min_radius_for_wind, self.min_bluntness_for_wind)
        {
            let speed = self.wind_speed.sample(rnd);
            let direction = random_between(rnd, 0.0, std::f32::consts::PI);
            Wind {
                origin_y: o.1,
                speed: Some(((mth_cos(direction as f64) * speed) as f64, (mth_sin(direction as f64) * speed) as f64)),
                max_offset: 16 - radius,
            }
        } else {
            Wind { origin_y: 0, speed: None, max_offset: 0 }
        };
        let a = tite.settle(r, &wind);
        let b = mite.settle(r, &wind);
        if a {
            tite.place_blocks(r, rnd, &wind);
        }
        if b {
            mite.place_blocks(r, rnd, &wind);
        }
        true
    }
}
