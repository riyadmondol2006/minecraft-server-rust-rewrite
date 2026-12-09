//! Feature types (vanilla `FeatureTypes`): parsing and placement dispatch, plus the simple ones
//! (selectors, sequence, overlay, simple_block, ore, scattered_ore, no_op).

use std::sync::Arc;

use mc_data::BlockState;
use serde_json::Value;

use super::blocks::{self, blk};
use super::provider::Provider;
use super::rule_test::RuleTest;
use super::survive::{Cls, can_survive, class_of};
use super::{FeatureLoader, PlacedFeature};
use crate::density::DfError;
use crate::density::parse::{PResult, int_value};
use crate::mth;
use crate::proto::Hm;
use crate::random::Rng;
use crate::region::{UPDATE_CLIENTS, WorldGenRegion};
use crate::valueprov::{Weighted, get, get_f32, opt_bool, type_name};

fn err<T>(m: impl Into<String>) -> PResult<T> {
    Err(DfError(m.into()))
}

/// vanilla `BlockReplacement` (`target` + `state`).
#[derive(Debug)]
pub struct Replacement {
    pub target: RuleTest,
    pub state: BlockState,
}

#[derive(Debug)]
pub struct OreConfig {
    pub targets: Vec<Replacement>,
    pub size: i32,
    pub discard_chance_on_air_exposure: f32,
}

pub enum FeatureKind {
    NoOp,
    RandomSelector {
        features: Vec<(Arc<PlacedFeature>, f32)>,
        default: Arc<PlacedFeature>,
    },
    SimpleRandomSelector(Vec<Arc<PlacedFeature>>),
    RandomBooleanSelector(Arc<PlacedFeature>, Arc<PlacedFeature>),
    WeightedRandomSelector(Weighted<Arc<PlacedFeature>>),
    Sequence(Vec<Arc<PlacedFeature>>),
    Overlay(Vec<Arc<PlacedFeature>>),
    SimpleBlock {
        to_place: Arc<Provider>,
        schedule_tick: bool,
    },
    Ore(OreConfig),
    ScatteredOre(OreConfig),
    Other(Box<dyn super::FeatureImpl>),
    /// A feature type the port does not implement yet: places nothing (logged at load).
    Unimplemented(String),
}

fn placed_list(l: &FeatureLoader, v: &Value, key: &str) -> PResult<Vec<Arc<PlacedFeature>>> {
    let items = crate::holder::holder_set(l.loader, "worldgen/placed_feature", get(v, key)?)?;
    if items.is_empty() {
        return err(format!("{key} must not be empty"));
    }
    items.iter().map(|x| l.placed_feature(x)).collect()
}

fn ore_config(l: &FeatureLoader, v: &Value) -> PResult<OreConfig> {
    let a = get(v, "targets")?.as_array().ok_or_else(|| DfError("targets must be a list".into()))?;
    let mut targets = Vec::with_capacity(a.len());
    for t in a {
        targets.push(Replacement { target: RuleTest::parse(l, get(t, "target")?)?, state: l.block_state(get(t, "state")?)? });
    }
    let size = int_value(get(v, "size")?)?;
    if !(0..=64).contains(&size) {
        return err("size out of range [0, 64]");
    }
    let d = get_f32(v, "discard_chance_on_air_exposure")?;
    if !(0.0..=1.0).contains(&d) {
        return err("discard_chance_on_air_exposure out of range");
    }
    Ok(OreConfig { targets, size, discard_chance_on_air_exposure: d })
}

impl FeatureKind {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<FeatureKind> {
        let t = type_name(v)?;
        Ok(match t.as_str() {
            "minecraft:no_op" => FeatureKind::NoOp,
            "minecraft:random_selector" => {
                let a = get(v, "features")?.as_array().ok_or_else(|| DfError("features must be a list".into()))?;
                let mut features = Vec::with_capacity(a.len());
                for e in a {
                    let chance = get_f32(e, "chance")?;
                    if !(0.0..=1.0).contains(&chance) {
                        return err("chance out of range");
                    }
                    features.push((l.placed_feature(get(e, "feature")?)?, chance));
                }
                FeatureKind::RandomSelector { features, default: l.placed_feature(get(v, "default")?)? }
            }
            "minecraft:simple_random_selector" => FeatureKind::SimpleRandomSelector(placed_list(l, v, "features")?),
            "minecraft:random_boolean_selector" => {
                FeatureKind::RandomBooleanSelector(l.placed_feature(get(v, "feature_true")?)?, l.placed_feature(get(v, "feature_false")?)?)
            }
            "minecraft:weighted_random_selector" => {
                FeatureKind::WeightedRandomSelector(Weighted::parse(get(v, "features")?, |x| l.placed_feature(x))?)
            }
            "minecraft:sequence" => FeatureKind::Sequence(placed_list(l, v, "features")?),
            "minecraft:overlay" => FeatureKind::Overlay(placed_list(l, v, "features")?),
            "minecraft:simple_block" => {
                FeatureKind::SimpleBlock { to_place: l.provider(get(v, "to_place")?)?, schedule_tick: opt_bool(v, "schedule_tick", false)? }
            }
            "minecraft:ore" => FeatureKind::Ore(ore_config(l, v)?),
            "minecraft:scattered_ore" => FeatureKind::ScatteredOre(ore_config(l, v)?),
            other => match super::other_kinds::parse(l, other, v)? {
                Some(f) => FeatureKind::Other(f),
                None => {
                    l.note_unimplemented(other);
                    FeatureKind::Unimplemented(other.to_string())
                }
            },
        })
    }

    pub fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        match self {
            FeatureKind::NoOp => true,
            FeatureKind::RandomSelector { features, default } => {
                for (f, chance) in features {
                    if rnd.next_float() < *chance {
                        return f.place(r, rnd, o);
                    }
                }
                default.place(r, rnd, o)
            }
            FeatureKind::SimpleRandomSelector(list) => {
                let i = rnd.next_int_bound(list.len() as i32) as usize;
                list[i].place(r, rnd, o)
            }
            FeatureKind::RandomBooleanSelector(t, f) => {
                if rnd.next_bool() {
                    t.place(r, rnd, o)
                } else {
                    f.place(r, rnd, o)
                }
            }
            FeatureKind::WeightedRandomSelector(w) => match w.pick(rnd) {
                Some(f) => f.clone().place(r, rnd, o),
                None => false,
            },
            FeatureKind::Sequence(list) => {
                for f in list {
                    if !f.place(r, rnd, o) {
                        return false;
                    }
                }
                true
            }
            FeatureKind::Overlay(list) => {
                let mut any = false;
                for f in list {
                    any |= f.place(r, rnd, o);
                }
                any
            }
            FeatureKind::SimpleBlock { to_place, schedule_tick } => place_simple_block(r, rnd, o, to_place, *schedule_tick),
            FeatureKind::Ore(c) => place_ore(r, rnd, o, c),
            FeatureKind::ScatteredOre(c) => place_scattered_ore(r, rnd, o, c),
            FeatureKind::Other(f) => f.place(r, rnd, o),
            FeatureKind::Unimplemented(_) => {
                r.unimplemented_attempts += 1;
                false
            }
        }
    }
}

/// vanilla `DoublePlantBlock.copyWaterloggedFrom` + `placeAt`.
pub fn place_double_plant(r: &mut WorldGenRegion, s: BlockState, x: i32, y: i32, z: i32, flags: i32) {
    let lower = copy_waterlogged_from(r, x, y, z, blocks::set(s, "half", "lower"));
    r.set_block(x, y, z, lower, flags);
    let upper = copy_waterlogged_from(r, x, y + 1, z, blocks::set(s, "half", "upper"));
    r.set_block(x, y + 1, z, upper, flags);
}

/// vanilla `DoublePlantBlock.copyWaterloggedFrom`.
pub fn copy_waterlogged_from(r: &WorldGenRegion, x: i32, y: i32, z: i32, s: BlockState) -> BlockState {
    if s.get("waterlogged").is_some() { blocks::set_bool(s, "waterlogged", r.block(x, y, z).block() == blk().water) } else { s }
}

/// vanilla `SimpleBlockFeature.place`.
fn place_simple_block(r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32), to_place: &Provider, schedule_tick: bool) -> bool {
    let (x, y, z) = o;
    let Some(s) = to_place.get_optional_state(r, rnd, x, y, z) else { return false };
    if !can_survive(r, s, x, y, z) {
        return false;
    }
    let cls = class_of(s.block());
    if super::survive::is_double_plant(s.block()) {
        let above = r.block(x, y + 1, z);
        if above.is_air() || (s.fluid() == above.fluid() && blocks::can_be_replaced(above)) {
            place_double_plant(r, s, x, y, z, UPDATE_CLIENTS);
        } else {
            return false;
        }
    } else if cls == Cls::MossyCarpet {
        super::shape::mossy_carpet_place_at(r, x, y, z, UPDATE_CLIENTS);
    } else {
        r.set_block(x, y, z, s, UPDATE_CLIENTS);
    }
    if schedule_tick {
        let b = r.block(x, y, z).block();
        r.schedule_block_tick(x, y, z, b);
    }
    true
}

/// `AbstractOreFeature.shouldSkipAirCheck`.
fn should_skip_air_check(rnd: &mut dyn Rng, discard: f32) -> bool {
    if discard <= 0.0 {
        return true;
    }
    discard < 1.0 && rnd.next_float() >= discard
}

/// `AbstractOreFeature.canPlaceOre`.
#[allow(clippy::too_many_arguments)]
fn can_place_ore(
    get: &dyn Fn(i32, i32, i32) -> BlockState,
    s: BlockState,
    rnd: &mut dyn Rng,
    t: &Replacement,
    x: i32,
    y: i32,
    z: i32,
    discard: f32,
) -> bool {
    if t.target.test(s, y, rnd) {
        if should_skip_air_check(rnd, discard) {
            return true;
        }
        // isAdjacentToAir: Direction.values() order.
        for d in blocks::Dir::ALL {
            let (dx, dy, dz) = d.step();
            if get(x + dx, y + dy, z + dz).is_air() {
                return false;
            }
        }
        return true;
    }
    false
}

/// vanilla `OreFeature.place` + `doPlace`.
fn place_ore(r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32), c: &OreConfig) -> bool {
    let (ox, oy, oz) = o;
    let dir = rnd.next_float() * std::f32::consts::PI;
    let spread = c.size as f32 / 8.0f32;
    let max_radius = mth::ceil_f((c.size as f32 / 16.0f32 * 2.0f32 + 1.0f32) / 2.0f32);
    let sd = (dir as f64).sin() * spread as f64;
    let cd = (dir as f64).cos() * spread as f64;
    let x0 = ox as f64 + sd;
    let x1 = ox as f64 - sd;
    let z0 = oz as f64 + cd;
    let z1 = oz as f64 - cd;
    let y0 = (oy + rnd.next_int_bound(3) - 2) as f64;
    let y1 = (oy + rnd.next_int_bound(3) - 2) as f64;
    let ceil_spread = mth::ceil_f(spread);
    let x_start = ox - ceil_spread - max_radius;
    let y_start = oy - 2 - max_radius;
    let z_start = oz - ceil_spread - max_radius;
    let size_xz = 2 * (ceil_spread + max_radius);
    let size_y = 2 * (2 + max_radius);
    for xp in x_start..=x_start + size_xz {
        for zp in z_start..=z_start + size_xz {
            if y_start <= r.height(Hm::OceanFloorWg, xp, zp) {
                return do_place_ore(r, rnd, c, (x0, x1, z0, z1, y0, y1), (x_start, y_start, z_start), size_xz, size_y);
            }
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn do_place_ore(
    r: &mut WorldGenRegion,
    rnd: &mut dyn Rng,
    c: &OreConfig,
    p: (f64, f64, f64, f64, f64, f64),
    start: (i32, i32, i32),
    size_xz: i32,
    size_y: i32,
) -> bool {
    let (x0, x1, z0, z1, y0, y1) = p;
    let (x_start, y_start, z_start) = start;
    let size = c.size as usize;
    let mut placed = 0;
    let mut tested = vec![0u64; ((size_xz * size_y * size_xz).max(1) as usize).div_ceil(64) + 1];
    let mut data = vec![0f64; size * 4];
    for i in 0..size {
        let step = i as f32 / c.size as f32;
        let xx = mth::lerp_d(step as f64, x0, x1);
        let yy = mth::lerp_d(step as f64, y0, y1);
        let zz = mth::lerp_d(step as f64, z0, z1);
        let ss = rnd.next_double() * c.size as f64 / 16.0;
        let rr = ((crate::carver::sin((std::f32::consts::PI * step) as f64) + 1.0f32) as f64 * ss + 1.0) / 2.0;
        data[i * 4] = xx;
        data[i * 4 + 1] = yy;
        data[i * 4 + 2] = zz;
        data[i * 4 + 3] = rr;
    }
    for i1 in 0..size.saturating_sub(1) {
        if data[i1 * 4 + 3] > 0.0 {
            for i2 in i1 + 1..size {
                if data[i2 * 4 + 3] > 0.0 {
                    let dx = data[i1 * 4] - data[i2 * 4];
                    let dy = data[i1 * 4 + 1] - data[i2 * 4 + 1];
                    let dz = data[i1 * 4 + 2] - data[i2 * 4 + 2];
                    let dr = data[i1 * 4 + 3] - data[i2 * 4 + 3];
                    if dr * dr > dx * dx + dy * dy + dz * dz {
                        if dr > 0.0 {
                            data[i2 * 4 + 3] = -1.0;
                        } else {
                            data[i1 * 4 + 3] = -1.0;
                        }
                    }
                }
            }
        }
    }
    for i3 in 0..size {
        let rad = data[i3 * 4 + 3];
        if rad < 0.0 {
            continue;
        }
        let (xx, yy, zz) = (data[i3 * 4], data[i3 * 4 + 1], data[i3 * 4 + 2]);
        let x_min = mth::floor(xx - rad).max(x_start);
        let y_min = mth::floor(yy - rad).max(y_start);
        let z_min = mth::floor(zz - rad).max(z_start);
        let x_max = mth::floor(xx + rad).max(x_min);
        let y_max = mth::floor(yy + rad).max(y_min);
        let z_max = mth::floor(zz + rad).max(z_min);
        for x in x_min..=x_max {
            let xd = (x as f64 + 0.5 - xx) / rad;
            if xd * xd >= 1.0 {
                continue;
            }
            for y in y_min..=y_max {
                let yd = (y as f64 + 0.5 - yy) / rad;
                if xd * xd + yd * yd >= 1.0 {
                    continue;
                }
                for z in z_min..=z_max {
                    let zd = (z as f64 + 0.5 - zz) / rad;
                    if xd * xd + yd * yd + zd * zd < 1.0 && !r.is_outside_build_height(y) {
                        let bit = ((x - x_start) + (y - y_start) * size_xz + (z - z_start) * size_xz * size_y) as usize;
                        let (w, m) = (bit >> 6, 1u64 << (bit & 63));
                        if w >= tested.len() {
                            tested.resize(w + 1, 0);
                        }
                        if tested[w] & m != 0 {
                            continue;
                        }
                        tested[w] |= m;
                        if !r.ensure_can_write(x, z) {
                            continue;
                        }
                        // BulkSectionAccess: direct section access (no heightmap update).
                        let s = r.block(x, y, z);
                        for t in &c.targets {
                            let ok = {
                                let rr: &WorldGenRegion = r;
                                let get = |gx: i32, gy: i32, gz: i32| -> BlockState {
                                    if rr.is_outside_build_height(gy) { BlockState::AIR } else { rr.block(gx, gy, gz) }
                                };
                                can_place_ore(&get, s, rnd, t, x, y, z, c.discard_chance_on_air_exposure)
                            };
                            if ok {
                                if let Some(ch) = r.chunk_mut(x, z) {
                                    ch.set_raw(x & 15, y, z & 15, t.state);
                                }
                                r.log_side(crate::region::SideWrite::Section { pos: (x, y, z), state: t.state });
                                placed += 1;
                                break;
                            }
                        }
                    }
                }
            }
        }
    }
    placed > 0
}

/// vanilla `ScatteredOreFeature.place`.
fn place_scattered_ore(r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32), c: &OreConfig) -> bool {
    let tries = rnd.next_int_bound(c.size + 1);
    for i in 0..tries {
        let maxd = i.min(7);
        let mut axis = || -> i32 {
            let a = rnd.next_float();
            let b = rnd.next_float();
            mth::round_f((a - b) * maxd as f32)
        };
        let dx = axis();
        let dy = axis();
        let dz = axis();
        let (x, y, z) = (o.0 + dx, o.1 + dy, o.2 + dz);
        let s = r.block(x, y, z);
        for t in &c.targets {
            let ok = {
                let rr: &WorldGenRegion = r;
                let get = |gx: i32, gy: i32, gz: i32| rr.block(gx, gy, gz);
                can_place_ore(&get, s, rnd, t, x, y, z, c.discard_chance_on_air_exposure)
            };
            if ok {
                r.set_block(x, y, z, t.state, UPDATE_CLIENTS);
                break;
            }
        }
    }
    true
}
