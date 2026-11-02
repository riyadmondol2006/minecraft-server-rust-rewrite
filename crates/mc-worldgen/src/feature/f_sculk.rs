//! vanilla `SculkPatchFeature` driving the world-generation `SculkSpreader`
//! (`createWorldGenSpreader`: replaceable `#sculk_replaceable_world_gen`, growth cost 50, no-growth
//! radius 1, charge decay rate 5, additional decay rate 10) with the `SculkBlock`,
//! `SculkVeinBlock` and default `SculkBehaviour` charge rules.

use mc_data::BlockState;
use serde_json::Value;

use super::blocks::{self, Dir, Support, T, blk};
use super::f_patch::{DEFAULT_SPREAD_ORDER, SpreadType, default_multiface, shuffle, spread_all};
use super::other_kinds::FeatureImpl;
use super::survive::can_attach_to;
use crate::density::DfError;
use crate::density::parse::PResult;
use crate::random::Rng;
use crate::region::WorldGenRegion;
use crate::valueprov::get_i32;

type P = (i32, i32, i32);

const GROWTH_SPAWN_COST: i32 = 50;
const NO_GROWTH_RADIUS: i32 = 1;
const CHARGE_DECAY_RATE: i32 = 5;
const ADDITIONAL_DECAY_RATE: i32 = 10;
const MAX_CURSORS: usize = 32;
const MAX_CHARGE: i32 = 1000;
const UPDATE_ALL: i32 = 3;

fn int_in(v: &Value, key: &str, min: i32, max: i32) -> PResult<i32> {
    let x = get_i32(v, key)?;
    if x < min || x > max {
        return Err(DfError(format!("{key}: value {x} outside [{min}, {max}]")));
    }
    Ok(x)
}

#[inline]
fn add(p: P, d: Dir) -> P {
    let (dx, dy, dz) = d.step();
    (p.0 + dx, p.1 + dy, p.2 + dz)
}

#[inline]
fn st(r: &WorldGenRegion, p: P) -> BlockState {
    r.block(p.0, p.1, p.2)
}

/// vanilla `SculkPatchFeature`.
pub struct SculkPatch {
    charge_count: i32,
    amount_per_charge: i32,
    spread_attempts: i32,
    growth_rounds: i32,
    spread_rounds: i32,
}

impl SculkPatch {
    pub fn parse(v: &Value) -> PResult<Self> {
        Ok(SculkPatch {
            charge_count: int_in(v, "charge_count", 1, 32)?,
            amount_per_charge: int_in(v, "amount_per_charge", 1, 500)?,
            spread_attempts: int_in(v, "spread_attempts", 1, 64)?,
            growth_rounds: int_in(v, "growth_rounds", 0, 8)?,
            spread_rounds: int_in(v, "spread_rounds", 0, 8)?,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Behaviour {
    Sculk,
    Vein,
    Default,
}

fn behaviour(s: BlockState) -> Behaviour {
    let b = blk();
    if s.block() == b.sculk {
        Behaviour::Sculk
    } else if s.block() == b.sculk_vein {
        Behaviour::Vein
    } else {
        Behaviour::Default
    }
}

fn is_sculk_behaviour(s: BlockState) -> bool {
    behaviour(s) != Behaviour::Default
}

fn has_face(s: BlockState, d: Dir) -> bool {
    s.get(d.name()) == Some("true")
}

/// `MultifaceBlock.availableFaces` (only multiface blocks report faces).
fn available_faces(s: BlockState) -> Vec<Dir> {
    if s.block() != blk().sculk_vein {
        return Vec::new();
    }
    Dir::ALL.into_iter().filter(|d| has_face(s, *d)).collect()
}

/// `ChargeCursor.NON_CORNER_NEIGHBOURS` in `BlockPos.betweenClosed` order (x, then y, then z).
fn non_corner_neighbours() -> Vec<P> {
    let mut v = Vec::with_capacity(18);
    for z in -1..=1 {
        for y in -1..=1 {
            for x in -1..=1 {
                if (x == 0 || y == 0 || z == 0) && (x, y, z) != (0, 0, 0) {
                    v.push((x, y, z));
                }
            }
        }
    }
    v
}

struct Cursor {
    pos: P,
    charge: i32,
    update_delay: i32,
    decay_delay: i32,
    /// `null` until the cursor first moves.
    facings: Option<Vec<Dir>>,
}

/// `SculkVeinBlock.regrow`.
fn regrow(r: &mut WorldGenRegion, pos: P, existing: BlockState, faces: &[Dir]) -> bool {
    let mut s = default_multiface(blk().sculk_vein);
    let mut any = false;
    for &f in faces {
        if can_attach_to(st(r, add(pos, f)), f) {
            s = blocks::set_bool(s, f.name(), true);
            any = true;
        }
    }
    if !any {
        return false;
    }
    if !existing.fluid().is_empty() {
        s = blocks::set_bool(s, "waterlogged", true);
    }
    r.set_block(pos.0, pos.1, pos.2, s, UPDATE_ALL);
    true
}

fn attempt_spread_vein(b: Behaviour, r: &mut WorldGenRegion, pos: P, state: BlockState, facings: &Option<Vec<Dir>>) -> bool {
    let vein = blk().sculk_vein;
    match (b, facings) {
        (Behaviour::Default, None) => {
            let here = st(r, pos);
            spread_all(r, vein, &[SpreadType::SamePosition], here, pos, true) > 0
        }
        (Behaviour::Default, Some(f)) if !f.is_empty() => {
            if !state.is_air() && state.fluid().kind != "minecraft:water" {
                false
            } else {
                regrow(r, pos, state, f)
            }
        }
        _ => spread_all(r, vein, &DEFAULT_SPREAD_ORDER, state, pos, true) > 0,
    }
}

/// `SculkVeinBlock.onDischarged`.
fn vein_on_discharged(r: &mut WorldGenRegion, state: BlockState, pos: P) {
    let b = blk();
    if state.block() != b.sculk_vein {
        return;
    }
    let mut s = state;
    for d in Dir::ALL {
        if has_face(s, d) && st(r, add(pos, d)).block() == b.sculk {
            s = blocks::set_bool(s, d.name(), false);
        }
    }
    if !Dir::ALL.iter().any(|d| has_face(s, *d)) {
        s = if st(r, pos).fluid().is_empty() { BlockState::AIR } else { b.water.default_state() };
    }
    r.set_block(pos.0, pos.1, pos.2, s, UPDATE_ALL);
}

fn on_discharged(b: Behaviour, r: &mut WorldGenRegion, state: BlockState, pos: P) {
    if b == Behaviour::Vein {
        vein_on_discharged(r, state, pos);
    }
}

fn dist_sqr(a: P, b: P) -> f64 {
    let (dx, dy, dz) = ((a.0 - b.0) as f64, (a.1 - b.1) as f64, (a.2 - b.2) as f64);
    dx * dx + dy * dy + dz * dz
}

/// `SculkBlock.canPlaceGrowth`.
fn can_place_growth(r: &WorldGenRegion, pos: P) -> bool {
    let above = st(r, (pos.0, pos.1 + 1, pos.2));
    let ok = above.is_air() || (above.block() == blk().water && above.fluid().kind == "minecraft:water");
    if !ok {
        return false;
    }
    let tags = r.tags();
    let mut n = 0;
    for x in pos.0 - 4..=pos.0 + 4 {
        for y in pos.1..=pos.1 + 2 {
            for z in pos.2 - 4..=pos.2 + 4 {
                if tags.is(r.block(x, y, z), T::SculkGrowthInhibitors) {
                    n += 1;
                    if n > 2 {
                        return false;
                    }
                }
            }
        }
    }
    true
}

fn decay_penalty(pos: P, origin: P, charge: i32) -> i32 {
    let d = (dist_sqr(pos, origin).sqrt() as f32) - NO_GROWTH_RADIUS as f32;
    let outer = d * d;
    let max_reach = (24 - NO_GROWTH_RADIUS) * (24 - NO_GROWTH_RADIUS);
    let factor = 1.0f32.min(outer / max_reach as f32);
    1.max((charge as f32 * factor * 0.5f32) as i32)
}

/// `SculkVeinBlock.attemptPlaceSculk`.
fn attempt_place_sculk(r: &mut WorldGenRegion, pos: P, rnd: &mut dyn Rng) -> bool {
    let b = blk();
    let state = st(r, pos);
    let mut dirs = Dir::ALL;
    shuffle(&mut dirs, rnd);
    for support in dirs {
        if !has_face(state, support) {
            continue;
        }
        let sp = add(pos, support);
        if !r.tags().is(st(r, sp), T::SculkReplaceableWorldGen) {
            continue;
        }
        let sculk = b.sculk.default_state();
        r.set_block(sp.0, sp.1, sp.2, sculk, UPDATE_ALL);
        spread_all(r, b.sculk_vein, &DEFAULT_SPREAD_ORDER, sculk, sp, true);
        let skip = support.opposite();
        for d in Dir::ALL {
            if d == skip {
                continue;
            }
            let vp = add(sp, d);
            let pv = st(r, vp);
            if pv.block() == b.sculk_vein {
                vein_on_discharged(r, pv, vp);
            }
        }
        return true;
    }
    false
}

fn attempt_use_charge(b: Behaviour, c: &Cursor, r: &mut WorldGenRegion, origin: P, rnd: &mut dyn Rng, spread_veins: bool) -> i32 {
    match b {
        Behaviour::Default => {
            if c.decay_delay > 0 {
                c.charge
            } else {
                0
            }
        }
        Behaviour::Sculk => {
            let charge = c.charge;
            if charge == 0 || rnd.next_int_bound(CHARGE_DECAY_RATE) != 0 {
                return charge;
            }
            let cp = c.pos;
            let close = dist_sqr(cp, origin) < (NO_GROWTH_RADIUS * NO_GROWTH_RADIUS) as f64;
            if !close && can_place_growth(r, cp) {
                if rnd.next_int_bound(GROWTH_SPAWN_COST) < charge {
                    let gp = (cp.0, cp.1 + 1, cp.2);
                    let bl = blk();
                    let mut g = if rnd.next_int_bound(11) == 0 {
                        blocks::set_bool(bl.sculk_shrieker.default_state(), "can_summon", true)
                    } else {
                        bl.sculk_sensor.default_state()
                    };
                    if blocks::has_prop(g, "waterlogged") && !st(r, gp).fluid().is_empty() {
                        g = blocks::set_bool(g, "waterlogged", true);
                    }
                    r.set_block(gp.0, gp.1, gp.2, g, UPDATE_ALL);
                }
                0.max(charge - GROWTH_SPAWN_COST)
            } else if rnd.next_int_bound(ADDITIONAL_DECAY_RATE) != 0 {
                charge
            } else {
                charge - if close { 1 } else { decay_penalty(cp, origin, charge) }
            }
        }
        Behaviour::Vein => {
            if spread_veins && attempt_place_sculk(r, c.pos, rnd) {
                c.charge - 1
            } else if rnd.next_int_bound(CHARGE_DECAY_RATE) == 0 {
                (c.charge as f32 * 0.5f32).floor() as i32
            } else {
                c.charge
            }
        }
    }
}

/// `SculkVeinBlock.hasSubstrateAccess` (note: the non-worldgen `#sculk_replaceable` tag).
fn has_substrate_access(r: &WorldGenRegion, s: BlockState, pos: P) -> bool {
    if s.block() != blk().sculk_vein {
        return false;
    }
    Dir::ALL.iter().any(|d| has_face(s, *d) && r.tags().is(st(r, add(pos, *d)), T::SculkReplaceable))
}

fn unobstructed(r: &WorldGenRegion, from: P, d: Dir) -> bool {
    let t = add(from, d);
    !blocks::is_face_sturdy(st(r, t), d.opposite(), Support::Full)
}

fn movement_unobstructed(r: &WorldGenRegion, from: P, to: P) -> bool {
    let delta = (to.0 - from.0, to.1 - from.1, to.2 - from.2);
    if delta.0.abs() + delta.1.abs() + delta.2.abs() == 1 {
        return true;
    }
    let dx = if delta.0 < 0 { Dir::West } else { Dir::East };
    let dy = if delta.1 < 0 { Dir::Down } else { Dir::Up };
    let dz = if delta.2 < 0 { Dir::North } else { Dir::South };
    if delta.0 == 0 {
        unobstructed(r, from, dy) || unobstructed(r, from, dz)
    } else if delta.1 == 0 {
        unobstructed(r, from, dx) || unobstructed(r, from, dz)
    } else {
        unobstructed(r, from, dx) || unobstructed(r, from, dy)
    }
}

fn valid_movement_pos(r: &WorldGenRegion, pos: P, rnd: &mut dyn Rng, origin: P, offsets: &[P]) -> Option<P> {
    let mut list = offsets.to_vec();
    shuffle(&mut list, rnd);
    let mut best = pos;
    for o in list {
        let n = (pos.0 + o.0, pos.1 + o.1, pos.2 + o.2);
        let d = (origin.0 - n.0) * (origin.0 - n.0) + (origin.2 - n.2) * (origin.2 - n.2);
        if d > 144 {
            continue;
        }
        let t = st(r, n);
        if is_sculk_behaviour(t) && movement_unobstructed(r, pos, n) {
            best = n;
            if has_substrate_access(r, t, n) {
                break;
            }
        }
    }
    if best == pos { None } else { Some(best) }
}

impl Cursor {
    fn update(&mut self, r: &mut WorldGenRegion, origin: P, rnd: &mut dyn Rng, spread_veins: bool, offsets: &[P]) {
        if self.charge <= 0 {
            return;
        }
        if self.update_delay > 0 {
            self.update_delay -= 1;
            return;
        }
        let mut cur = st(r, self.pos);
        let mut b = behaviour(cur);
        if spread_veins && attempt_spread_vein(b, r, self.pos, cur, &self.facings) && b != Behaviour::Sculk {
            // canChangeBlockStateOnSpread (false only for the sculk block)
            cur = st(r, self.pos);
            b = behaviour(cur);
        }
        self.charge = attempt_use_charge(b, self, r, origin, rnd, spread_veins);
        if self.charge <= 0 {
            on_discharged(b, r, cur, self.pos);
            return;
        }
        match valid_movement_pos(r, self.pos, rnd, origin, offsets) {
            Some(t) => {
                on_discharged(b, r, cur, self.pos);
                self.pos = t;
                cur = st(r, t);
            }
            None => {
                on_discharged(b, r, cur, self.pos);
                self.charge = 0;
                return;
            }
        }
        if is_sculk_behaviour(cur) {
            self.facings = Some(available_faces(cur));
        }
        self.decay_delay = if b == Behaviour::Default { (self.decay_delay - 1).max(0) } else { 1 };
        self.update_delay = 1;
    }
}

/// `SculkPatchFeature.canSpreadFrom`.
fn can_spread_from(r: &WorldGenRegion, o: P) -> bool {
    let start = st(r, o);
    if is_sculk_behaviour(start) {
        return true;
    }
    if !start.is_air() && !(start.block() == blk().water && blocks::fluid_is_source(start)) {
        return false;
    }
    Dir::ALL.iter().any(|d| blocks::is_collision_full_block(st(r, add(o, *d))))
}

impl FeatureImpl for SculkPatch {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: P) -> bool {
        if !can_spread_from(r, o) {
            return false;
        }
        let offsets = non_corner_neighbours();
        let mut cursors: Vec<Cursor> = Vec::new();
        for round in 0..self.spread_rounds + self.growth_rounds {
            for _ in 0..self.charge_count {
                let mut charge = self.amount_per_charge;
                while charge > 0 {
                    let c = charge.min(MAX_CHARGE);
                    if cursors.len() < MAX_CURSORS {
                        cursors.push(Cursor { pos: o, charge: c, update_delay: 0, decay_delay: 1, facings: None });
                    }
                    charge -= c;
                }
            }
            let spread_veins = round < self.spread_rounds;
            for _ in 0..self.spread_attempts {
                if cursors.is_empty() {
                    continue;
                }
                for c in cursors.iter_mut() {
                    // isPosUnreasonable: chessboard distance > 1024
                    if (c.pos.0 - o.0).abs().max((c.pos.1 - o.1).abs()).max((c.pos.2 - o.2).abs()) > 1024 {
                        c.charge = 0;
                        continue;
                    }
                    c.update(r, o, rnd, spread_veins, &offsets);
                }
                cursors.retain(|c| c.charge > 0);
            }
            cursors.clear();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn eighteen_non_corner_neighbours() {
        let v = super::non_corner_neighbours();
        assert_eq!(v.len(), 18);
        assert_eq!(v[0], (0, -1, -1));
        assert_eq!(v[17], (0, 1, 1));
    }
}
