//! vanilla `TreeFeature` (26.3: the feature record carries its configuration) with every trunk
//! placer, foliage placer, feature size, the mangrove root placer and all tree decorators.
//!
//! Order-sensitive details reproduced: the position sets are `java.util.HashSet`s
//! ([`JavaPosSet`]); decorators see Y-sorted (stable) copies of them; `updateLeaves` pops the
//! first element of the hash-ordered distance buckets; `updateShapeAtEdge` walks the voxel
//! faces in `DiscreteVoxelShape.forAllFaces` order.

use std::collections::HashSet;
use std::sync::Arc;

use mc_data::BlockState;
use serde_json::Value;

use super::blocks::{self, Dir, T, blk, random_horizontal};
use super::f_patch::shuffle;
use super::jcoll::JavaPosSet;
use super::other_kinds::FeatureImpl;
use super::predicate::BlockList;
use super::provider::{Provider, try_set};
use super::shape::{VoxelBits, optional_leaf_distance, update_shape_at_edge};
use super::{Feature, FeatureLoader};
use crate::bbox::BoundingBox;
use crate::density::DfError;
use crate::density::parse::PResult;
use crate::proto::Hm;
use crate::random::Rng;
use crate::region::WorldGenRegion;
use crate::valueprov::{IntProvider, get, get_f32, get_i32, opt_bool, opt_i32, type_name};

type P = (i32, i32, i32);

/// `TreeFeature.BLOCK_UPDATE_FLAGS` (neighbours | clients | known shape).
const FLAGS: i32 = 19;

fn err<T>(m: impl Into<String>) -> PResult<T> {
    Err(DfError(m.into()))
}

fn int_in(v: &Value, key: &str, min: i32, max: i32) -> PResult<i32> {
    let x = get_i32(v, key)?;
    if x < min || x > max {
        return err(format!("{key}: value {x} outside [{min}, {max}]"));
    }
    Ok(x)
}

fn opt_int_in(v: &Value, key: &str, default: i32, min: i32, max: i32) -> PResult<i32> {
    let x = opt_i32(v, key, default)?;
    if x < min || x > max {
        return err(format!("{key}: value {x} outside [{min}, {max}]"));
    }
    Ok(x)
}

fn prob(v: &Value, key: &str) -> PResult<f32> {
    let x = get_f32(v, key)?;
    if !(0.0..=1.0).contains(&x) {
        return err(format!("{key}: value {x} outside [0, 1]"));
    }
    Ok(x)
}

#[inline]
fn add(p: P, d: Dir) -> P {
    let (dx, dy, dz) = d.step();
    (p.0 + dx, p.1 + dy, p.2 + dz)
}

#[inline]
fn add_n(p: P, d: Dir, n: i32) -> P {
    let (dx, dy, dz) = d.step();
    (p.0 + dx * n, p.1 + dy * n, p.2 + dz * n)
}

#[inline]
fn st(r: &WorldGenRegion, p: P) -> BlockState {
    r.block(p.0, p.1, p.2)
}

/// vanilla `TreeFeature.validTreePos`: air or `#replaceable_by_trees`.
pub fn valid_tree_pos(r: &WorldGenRegion, p: P) -> bool {
    let s = st(r, p);
    s.is_air() || r.tags().is(s, T::ReplaceableByTrees)
}

fn is_water_fluid(s: BlockState) -> bool {
    blocks::fluid_kind(s) == blocks::FluidKind::Water
}

/// `FluidState.isSourceOfType(Fluids.WATER)`.
fn is_water_source(s: BlockState) -> bool {
    let f = s.fluid();
    f.kind == "minecraft:water" && f.source
}

/// The four position sets of `TreeFeature.place`.
#[derive(Default)]
struct Sets {
    roots: JavaPosSet,
    trunks: JavaPosSet,
    foliage: JavaPosSet,
    decorations: JavaPosSet,
}

fn put(r: &mut WorldGenRegion, set: &mut JavaPosSet, p: P, s: BlockState) {
    set.insert(p);
    r.set_block(p.0, p.1, p.2, s, FLAGS);
}

/// `FoliagePlacer.FoliageAttachment` (`doubleTrunk` = 2x2 size).
#[derive(Clone, Copy, Debug)]
struct Attachment {
    pos: P,
    radius_offset: i32,
    height_offset: i32,
    double: bool,
}

fn att(pos: P, radius_offset: i32, double: bool) -> Attachment {
    Attachment { pos, radius_offset, height_offset: 0, double }
}

// ------------------------------------------------------------------------------- feature size

enum FeatureSize {
    Two { limit: i32, lower: i32, upper: i32, min_clipped: Option<i32> },
    Three { limit: i32, upper_limit: i32, lower: i32, middle: i32, upper: i32, min_clipped: Option<i32> },
}

impl FeatureSize {
    fn parse(v: &Value) -> PResult<Self> {
        let min_clipped = match v.get("min_clipped_height") {
            Some(_) => Some(int_in(v, "min_clipped_height", 0, 80)?),
            None => None,
        };
        Ok(match type_name(v)?.as_str() {
            "minecraft:two_layers_feature_size" => FeatureSize::Two {
                limit: opt_int_in(v, "limit", 1, 0, 81)?,
                lower: opt_int_in(v, "lower_size", 0, 0, 16)?,
                upper: opt_int_in(v, "upper_size", 1, 0, 16)?,
                min_clipped,
            },
            "minecraft:three_layers_feature_size" => FeatureSize::Three {
                limit: opt_int_in(v, "limit", 1, 0, 80)?,
                upper_limit: opt_int_in(v, "upper_limit", 1, 0, 80)?,
                lower: opt_int_in(v, "lower_size", 0, 0, 16)?,
                middle: opt_int_in(v, "middle_size", 1, 0, 16)?,
                upper: opt_int_in(v, "upper_size", 1, 0, 16)?,
                min_clipped,
            },
            t => return err(format!("unknown feature size type {t}")),
        })
    }

    fn min_clipped(&self) -> Option<i32> {
        match self {
            FeatureSize::Two { min_clipped, .. } | FeatureSize::Three { min_clipped, .. } => *min_clipped,
        }
    }

    fn size_at(&self, tree_height: i32, yo: i32) -> i32 {
        match *self {
            FeatureSize::Two { limit, lower, upper, .. } => {
                if yo < limit {
                    lower
                } else {
                    upper
                }
            }
            FeatureSize::Three { limit, upper_limit, lower, middle, upper, .. } => {
                if yo < limit {
                    lower
                } else if yo >= tree_height - upper_limit {
                    upper
                } else {
                    middle
                }
            }
        }
    }
}

// ------------------------------------------------------------------------------- trunk placers

enum TrunkKind {
    Straight,
    Forking,
    Giant,
    MegaJungle,
    DarkOak,
    Fancy,
    Bending { min_height_for_leaves: i32, bend_length: IntProvider },
    UpwardsBranching { extra_branch_steps: IntProvider, branch_prob: f32, extra_branch_length: IntProvider, can_grow_through: BlockList },
    Cherry { branch_count: IntProvider, horizontal_length: IntProvider, start: (i32, i32), end: IntProvider },
    Poplar { above_branches: IntProvider, branch_amount: IntProvider },
}

struct TrunkPlacer {
    base: i32,
    rand_a: i32,
    rand_b: i32,
    kind: TrunkKind,
}

impl TrunkPlacer {
    fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        let base = int_in(v, "base_height", 0, 32)?;
        let rand_a = int_in(v, "height_rand_a", 0, 24)?;
        let rand_b = int_in(v, "height_rand_b", 0, 24)?;
        let kind = match type_name(v)?.as_str() {
            "minecraft:straight_trunk_placer" => TrunkKind::Straight,
            "minecraft:forking_trunk_placer" => TrunkKind::Forking,
            "minecraft:giant_trunk_placer" => TrunkKind::Giant,
            "minecraft:mega_jungle_trunk_placer" => TrunkKind::MegaJungle,
            "minecraft:dark_oak_trunk_placer" => TrunkKind::DarkOak,
            "minecraft:fancy_trunk_placer" => TrunkKind::Fancy,
            "minecraft:bending_trunk_placer" => {
                let min_height_for_leaves = opt_i32(v, "min_height_for_leaves", 1)?;
                if min_height_for_leaves < 1 {
                    return err("min_height_for_leaves must be positive");
                }
                TrunkKind::Bending { min_height_for_leaves, bend_length: IntProvider::parse_range(get(v, "bend_length")?, 1, 64)? }
            }
            "minecraft:upwards_branching_trunk_placer" => TrunkKind::UpwardsBranching {
                extra_branch_steps: IntProvider::parse_range(get(v, "extra_branch_steps")?, 1, i32::MAX)?,
                branch_prob: prob(v, "place_branch_per_log_probability")?,
                extra_branch_length: IntProvider::parse_range(get(v, "extra_branch_length")?, 0, i32::MAX)?,
                can_grow_through: l.block_list(get(v, "can_grow_through")?)?,
            },
            "minecraft:cherry_trunk_placer" => {
                // UniformInt.MAP_CODEC (no "type" field), values within [-16, 0].
                let sv = get(v, "branch_start_offset_from_top")?;
                let (a, b) = (int_in(sv, "min_inclusive", -16, 0)?, int_in(sv, "max_inclusive", -16, 0)?);
                if b < a {
                    return err(format!("Max must be at least min, min_inclusive: {a}, max_inclusive: {b}"));
                }
                if b - a < 1 {
                    return err("Need at least 2 blocks variation for the branch starts to fit both branches");
                }
                TrunkKind::Cherry {
                    branch_count: IntProvider::parse_range(get(v, "branch_count")?, 1, 3)?,
                    horizontal_length: IntProvider::parse_range(get(v, "branch_horizontal_length")?, 2, 16)?,
                    start: (a, b),
                    end: IntProvider::parse_range(get(v, "branch_end_offset_from_top")?, -16, 16)?,
                }
            }
            "minecraft:poplar_trunk_placer" => TrunkKind::Poplar {
                above_branches: IntProvider::parse_range(get(v, "trunk_height_above_branches")?, 0, 8)?,
                branch_amount: IntProvider::parse_range(get(v, "branch_amount")?, 1, 4)?,
            },
            t => return err(format!("unknown trunk placer type {t}")),
        };
        Ok(TrunkPlacer { base, rand_a, rand_b, kind })
    }

    fn tree_height(&self, rnd: &mut dyn Rng) -> i32 {
        self.base + rnd.next_int_bound(self.rand_a + 1) + rnd.next_int_bound(self.rand_b + 1)
    }

    /// `TrunkPlacer.validTreePos` (upwards branching also grows through `can_grow_through`).
    fn valid_tree_pos(&self, r: &WorldGenRegion, p: P) -> bool {
        if valid_tree_pos(r, p) {
            return true;
        }
        match &self.kind {
            TrunkKind::UpwardsBranching { can_grow_through, .. } => can_grow_through.contains(st(r, p).block()),
            _ => false,
        }
    }

    fn is_free(&self, r: &WorldGenRegion, p: P) -> bool {
        self.valid_tree_pos(r, p) || r.tags().is(st(r, p), T::Logs)
    }
}

// ------------------------------------------------------------------------------- foliage placers

enum FoliageKind {
    Blob(i32),
    Bush(i32),
    Fancy(i32),
    Acacia,
    DarkOak,
    Spruce(IntProvider),
    Pine(IntProvider),
    MegaPine(IntProvider),
    MegaJungle(i32),
    RandomSpread { foliage_height: IntProvider, attempts: i32 },
    Cherry { height: IntProvider, wide_hole: f32, corner_hole: f32, hanging: f32, hanging_ext: f32 },
    Poplar { height: IntProvider, side_hole: f32 },
}

struct FoliagePlacer {
    radius: IntProvider,
    offset: IntProvider,
    kind: FoliageKind,
}

impl FoliagePlacer {
    fn parse(v: &Value) -> PResult<Self> {
        let radius = IntProvider::parse_range(get(v, "radius")?, 0, 16)?;
        let offset = IntProvider::parse_range(get(v, "offset")?, 0, 16)?;
        let kind = match type_name(v)?.as_str() {
            "minecraft:blob_foliage_placer" => FoliageKind::Blob(int_in(v, "height", 0, 16)?),
            "minecraft:bush_foliage_placer" => FoliageKind::Bush(int_in(v, "height", 0, 16)?),
            "minecraft:fancy_foliage_placer" => FoliageKind::Fancy(int_in(v, "height", 0, 16)?),
            "minecraft:acacia_foliage_placer" => FoliageKind::Acacia,
            "minecraft:dark_oak_foliage_placer" => FoliageKind::DarkOak,
            "minecraft:spruce_foliage_placer" => FoliageKind::Spruce(IntProvider::parse_range(get(v, "trunk_height")?, 0, 24)?),
            "minecraft:pine_foliage_placer" => FoliageKind::Pine(IntProvider::parse_range(get(v, "height")?, 0, 24)?),
            "minecraft:mega_pine_foliage_placer" => FoliageKind::MegaPine(IntProvider::parse_range(get(v, "crown_height")?, 0, 24)?),
            "minecraft:jungle_foliage_placer" => FoliageKind::MegaJungle(int_in(v, "height", 0, 16)?),
            "minecraft:random_spread_foliage_placer" => FoliageKind::RandomSpread {
                foliage_height: IntProvider::parse_range(get(v, "foliage_height")?, 1, 512)?,
                attempts: int_in(v, "leaf_placement_attempts", 0, 256)?,
            },
            "minecraft:cherry_foliage_placer" => FoliageKind::Cherry {
                height: IntProvider::parse_range(get(v, "height")?, 4, 16)?,
                wide_hole: prob(v, "wide_bottom_layer_hole_chance")?,
                corner_hole: prob(v, "corner_hole_chance")?,
                hanging: prob(v, "hanging_leaves_chance")?,
                hanging_ext: prob(v, "hanging_leaves_extension_chance")?,
            },
            "minecraft:poplar_foliage_placer" => {
                FoliageKind::Poplar { height: IntProvider::parse_range(get(v, "height")?, 5, 16)?, side_hole: prob(v, "side_hole_chance")? }
            }
            t => return err(format!("unknown foliage placer type {t}")),
        };
        Ok(FoliagePlacer { radius, offset, kind })
    }

    fn foliage_height(&self, rnd: &mut dyn Rng, tree_height: i32) -> i32 {
        match &self.kind {
            FoliageKind::Blob(h) | FoliageKind::Bush(h) | FoliageKind::Fancy(h) | FoliageKind::MegaJungle(h) => *h,
            FoliageKind::Acacia => 0,
            FoliageKind::DarkOak => 4,
            FoliageKind::Spruce(trunk) => 4.max(tree_height - trunk.sample(rnd)),
            FoliageKind::Pine(h) | FoliageKind::MegaPine(h) => h.sample(rnd),
            FoliageKind::RandomSpread { foliage_height, .. } => foliage_height.sample(rnd),
            FoliageKind::Cherry { height, .. } | FoliageKind::Poplar { height, .. } => height.sample(rnd),
        }
    }

    fn foliage_radius(&self, rnd: &mut dyn Rng, trunk_height: i32) -> i32 {
        let base = self.radius.sample(rnd);
        match self.kind {
            FoliageKind::Pine(_) => base + rnd.next_int_bound((trunk_height + 1).max(1)),
            _ => base,
        }
    }

    /// `shouldSkipLocation` (unsigned distances).
    fn skip(&self, rnd: &mut dyn Rng, dx: i32, y: i32, dz: i32, cr: i32, double: bool) -> bool {
        match &self.kind {
            FoliageKind::Blob(_) => dx == cr && dz == cr && (rnd.next_int_bound(2) == 0 || y == 0),
            FoliageKind::Bush(_) => dx == cr && dz == cr && rnd.next_int_bound(2) == 0,
            FoliageKind::Fancy(_) => {
                let a = dx as f32 + 0.5;
                let b = dz as f32 + 0.5;
                a * a + b * b > (cr * cr) as f32
            }
            FoliageKind::Acacia => {
                if y == 0 {
                    (dx > 1 || dz > 1) && dx != 0 && dz != 0
                } else {
                    dx == cr && dz == cr && cr > 0
                }
            }
            FoliageKind::DarkOak => {
                if y == -1 && !double {
                    dx == cr && dz == cr
                } else if y == 1 {
                    dx + dz > cr * 2 - 2
                } else {
                    false
                }
            }
            FoliageKind::Spruce(_) | FoliageKind::Pine(_) => dx == cr && dz == cr && cr > 0,
            FoliageKind::MegaPine(_) | FoliageKind::MegaJungle(_) => dx + dz >= 7 || dx * dx + dz * dz > cr * cr,
            FoliageKind::RandomSpread { .. } => false,
            FoliageKind::Cherry { wide_hole, corner_hole, .. } => {
                if y == -1 && (dx == cr || dz == cr) && rnd.next_float() < *wide_hole {
                    return true;
                }
                let corner = dx == cr && dz == cr;
                if cr > 2 {
                    corner || (dx + dz > cr * 2 - 2 && rnd.next_float() < *corner_hole)
                } else {
                    corner && rnd.next_float() < *corner_hole
                }
            }
            // PoplarFoliagePlacer uses its own row placement; the generic one throws in vanilla.
            FoliageKind::Poplar { .. } => false,
        }
    }

    /// `shouldSkipLocationSigned`.
    fn skip_signed(&self, rnd: &mut dyn Rng, dx: i32, y: i32, dz: i32, cr: i32, double: bool) -> bool {
        if let FoliageKind::DarkOak = self.kind
            && y == 0
            && double
            && (dx == -cr || dx >= cr)
            && (dz == -cr || dz >= cr)
        {
            return true;
        }
        let (mdx, mdz) = if double { (dx.abs().min((dx - 1).abs()), dz.abs().min((dz - 1).abs())) } else { (dx.abs(), dz.abs()) };
        self.skip(rnd, mdx, y, mdz, cr, double)
    }
}

// ------------------------------------------------------------------------------- root placer

struct MangroveRoots {
    trunk_offset_y: IntProvider,
    root_provider: Arc<Provider>,
    above: Option<(Arc<Provider>, f32)>,
    can_grow_through: BlockList,
    muddy_roots_in: BlockList,
    muddy_roots_provider: Arc<Provider>,
    max_root_width: i32,
    max_root_length: i32,
    random_skew_chance: f32,
}

impl MangroveRoots {
    fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        if type_name(v)? != "minecraft:mangrove_root_placer" {
            return err(format!("unknown root placer type {}", type_name(v)?));
        }
        let above = match v.get("above_root_placement") {
            Some(a) => Some((l.provider(get(a, "above_root_provider")?)?, prob(a, "above_root_placement_chance")?)),
            None => None,
        };
        let m = get(v, "mangrove_root_placement")?;
        Ok(MangroveRoots {
            trunk_offset_y: IntProvider::parse(get(v, "trunk_offset_y")?)?,
            root_provider: l.provider(get(v, "root_provider")?)?,
            above,
            can_grow_through: l.block_list(get(m, "can_grow_through")?)?,
            muddy_roots_in: l.block_list(get(m, "muddy_roots_in")?)?,
            muddy_roots_provider: l.provider(get(m, "muddy_roots_provider")?)?,
            max_root_width: int_in(m, "max_root_width", 1, 12)?,
            max_root_length: int_in(m, "max_root_length", 1, 64)?,
            random_skew_chance: prob(m, "random_skew_chance")?,
        })
    }

    fn can_place_root(&self, r: &WorldGenRegion, p: P) -> bool {
        valid_tree_pos(r, p) || self.can_grow_through.contains(st(r, p).block())
    }

    /// `RootPlacer.getPotentiallyWaterloggedState` (any water fluid).
    fn waterlogged(r: &WorldGenRegion, p: P, s: BlockState) -> BlockState {
        if blocks::has_prop(s, "waterlogged") { blocks::set_bool(s, "waterlogged", is_water_fluid(st(r, p))) } else { s }
    }

    fn place_roots(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, s: &mut Sets, origin: P, trunk_origin: P) -> bool {
        let mut positions: Vec<P> = Vec::new();
        let mut c = origin;
        while c.1 < trunk_origin.1 {
            if !self.can_place_root(r, c) {
                return false;
            }
            c.1 += 1;
        }
        positions.push((trunk_origin.0, trunk_origin.1 - 1, trunk_origin.2));
        for d in Dir::HORIZONTAL {
            let p = add(trunk_origin, d);
            let mut in_dir: Vec<P> = Vec::new();
            if !self.simulate_roots(r, rnd, p, d, trunk_origin, &mut in_dir, 0) {
                return false;
            }
            positions.extend(in_dir);
            positions.push(add(trunk_origin, d));
        }
        for p in positions {
            self.place_root(r, rnd, s, p);
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn simulate_roots(&self, r: &WorldGenRegion, rnd: &mut dyn Rng, root: P, d: Dir, origin: P, out: &mut Vec<P>, layer: i32) -> bool {
        if layer == self.max_root_length || out.len() as i32 > self.max_root_length {
            return false;
        }
        for p in self.potential_root_positions(root, d, rnd, origin) {
            if self.can_place_root(r, p) {
                out.push(p);
                if !self.simulate_roots(r, rnd, p, d, origin, out, layer + 1) {
                    return false;
                }
            }
        }
        true
    }

    fn potential_root_positions(&self, p: P, prev: Dir, rnd: &mut dyn Rng, origin: P) -> Vec<P> {
        let below = (p.0, p.1 - 1, p.2);
        let next_to = add(p, prev);
        let width = (p.0 - origin.0).abs() + (p.1 - origin.1).abs() + (p.2 - origin.2).abs();
        let w = self.max_root_width;
        if width > w - 3 && width <= w {
            if rnd.next_float() < self.random_skew_chance { vec![below, (next_to.0, next_to.1 - 1, next_to.2)] } else { vec![below] }
        } else if width > w || rnd.next_float() < self.random_skew_chance {
            vec![below]
        } else if rnd.next_bool() {
            vec![next_to]
        } else {
            vec![below]
        }
    }

    fn place_root(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, s: &mut Sets, p: P) {
        if self.muddy_roots_in.contains(st(r, p).block()) {
            let m = self.muddy_roots_provider.get_state(r, rnd, p.0, p.1, p.2);
            let m = Self::waterlogged(r, p, m);
            put(r, &mut s.roots, p, m);
        } else if self.can_place_root(r, p) {
            let root = self.root_provider.get_state(r, rnd, p.0, p.1, p.2);
            let root = Self::waterlogged(r, p, root);
            put(r, &mut s.roots, p, root);
            if let Some((prov, chance)) = &self.above {
                let a = (p.0, p.1 + 1, p.2);
                if rnd.next_float() < *chance && st(r, a).is_air() {
                    let v = prov.get_state(r, rnd, a.0, a.1, a.2);
                    let v = Self::waterlogged(r, a, v);
                    put(r, &mut s.roots, a, v);
                }
            }
        }
    }
}

// ------------------------------------------------------------------------------- decorators

enum Decorator {
    TrunkVine,
    LeaveVine(f32),
    Cocoa(f32),
    Beehive(f32),
    AlterGround(Arc<Provider>),
    AttachedToLeaves { probability: f32, excl_xz: i32, excl_y: i32, provider: Arc<Provider>, required_empty: i32, directions: Vec<Dir> },
    AttachedToLogs { probability: f32, provider: Arc<Provider>, directions: Vec<Dir> },
    PlaceOnGround { tries: i32, radius: i32, height: i32, provider: Arc<Provider> },
    PaleMoss { leaves: f32, trunk: f32, ground: f32, patch: Option<Arc<Feature>> },
    CreakingHeart(f32),
    ShelfMushroom(f32),
}

fn directions(v: &Value) -> PResult<Vec<Dir>> {
    let a = get(v, "directions")?.as_array().ok_or_else(|| DfError("directions must be a list".into()))?;
    if a.is_empty() {
        return err("directions must not be empty");
    }
    a.iter().map(|d| d.as_str().and_then(Dir::from_name).ok_or_else(|| DfError("bad direction".into()))).collect()
}

impl Decorator {
    fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        Ok(match type_name(v)?.as_str() {
            "minecraft:trunk_vine" => Decorator::TrunkVine,
            "minecraft:leave_vine" => Decorator::LeaveVine(prob(v, "probability")?),
            "minecraft:cocoa" => Decorator::Cocoa(prob(v, "probability")?),
            "minecraft:beehive" => Decorator::Beehive(prob(v, "probability")?),
            "minecraft:alter_ground" => Decorator::AlterGround(l.provider(get(v, "provider")?)?),
            "minecraft:attached_to_leaves" => Decorator::AttachedToLeaves {
                probability: prob(v, "probability")?,
                excl_xz: int_in(v, "exclusion_radius_xz", 0, 16)?,
                excl_y: int_in(v, "exclusion_radius_y", 0, 16)?,
                provider: l.provider(get(v, "block_provider")?)?,
                required_empty: int_in(v, "required_empty_blocks", 1, 16)?,
                directions: directions(v)?,
            },
            "minecraft:attached_to_logs" => Decorator::AttachedToLogs {
                probability: prob(v, "probability")?,
                provider: l.provider(get(v, "block_provider")?)?,
                directions: directions(v)?,
            },
            "minecraft:place_on_ground" => {
                let tries = opt_i32(v, "tries", 128)?;
                let radius = opt_i32(v, "radius", 2)?;
                let height = opt_i32(v, "height", 1)?;
                if tries < 1 || radius < 0 || height < 0 {
                    return err("place_on_ground: tries must be positive, radius/height non-negative");
                }
                Decorator::PlaceOnGround { tries, radius, height, provider: l.provider(get(v, "block_state_provider")?)? }
            }
            "minecraft:pale_moss" => Decorator::PaleMoss {
                leaves: prob(v, "leaves_probability")?,
                trunk: prob(v, "trunk_probability")?,
                ground: prob(v, "ground_probability")?,
                // VegetationFeatures.PALE_MOSS_PATCH looked up in the feature registry (optional).
                patch: l.feature(&Value::String("minecraft:pale_moss_patch".into())).ok(),
            },
            "minecraft:creaking_heart" => Decorator::CreakingHeart(prob(v, "probability")?),
            "minecraft:shelf_mushroom" => Decorator::ShelfMushroom(prob(v, "probability")?),
            t => return err(format!("unknown tree decorator type {t}")),
        })
    }
}

/// `TreeDecorator.Context`: Y-sorted (stable) copies of the hash sets.
struct DecoCtx {
    logs: Vec<P>,
    leaves: Vec<P>,
    roots: Vec<P>,
}

impl DecoCtx {
    fn new(s: &Sets) -> Self {
        let sorted = |set: &JavaPosSet| {
            let mut v = set.to_vec();
            v.sort_by_key(|p| p.1);
            v
        };
        DecoCtx { logs: sorted(&s.trunks), leaves: sorted(&s.foliage), roots: sorted(&s.roots) }
    }

    /// `TreeFeature.getLowestTrunkOrRootOfTree`.
    fn lowest_trunk_or_root(&self) -> Vec<P> {
        if self.roots.is_empty() {
            self.logs.clone()
        } else if !self.logs.is_empty() && self.roots[0].1 == self.logs[0].1 {
            let mut v = self.logs.clone();
            v.extend_from_slice(&self.roots);
            v
        } else {
            self.roots.clone()
        }
    }
}

fn is_air(r: &WorldGenRegion, p: P) -> bool {
    st(r, p).is_air()
}

fn deco(r: &mut WorldGenRegion, s: &mut Sets, p: P, state: BlockState) {
    put(r, &mut s.decorations, p, state);
}

fn place_vine(r: &mut WorldGenRegion, s: &mut Sets, p: P, face: &str) {
    deco(r, s, p, blocks::set_bool(blk().vine.default_state(), face, true));
}

fn add_hanging_vine(r: &mut WorldGenRegion, s: &mut Sets, p: P, face: &str) {
    place_vine(r, s, p, face);
    let mut left = 4;
    let mut q = (p.0, p.1 - 1, p.2);
    while is_air(r, q) && left > 0 {
        place_vine(r, s, q, face);
        q.1 -= 1;
        left -= 1;
    }
}

/// `TreeDecorator.Context.isWaterOrWaterNearby` (the water block itself).
fn water_or_water_nearby(r: &WorldGenRegion, p: P) -> bool {
    let w = blk().water;
    [p, add(p, Dir::East), add(p, Dir::West), add(p, Dir::North), add(p, Dir::South)].iter().any(|q| st(r, *q).block() == w)
}

fn shelf_replaceable(r: &WorldGenRegion, p: P) -> bool {
    blocks::can_be_replaced(st(r, p)) && !water_or_water_nearby(r, p)
}

fn place_shelf_mushroom(r: &mut WorldGenRegion, rnd: &mut dyn Rng, s: &mut Sets, p: P, facing: Dir) {
    let age = rnd.next_int_bound(2);
    let m = blocks::set_int(blk().shelf_mushroom.default_state(), "age", age);
    deco(r, s, p, blocks::set(m, "facing", facing.name()));
}

fn has_shelf_mushroom(r: &WorldGenRegion, p: P) -> bool {
    st(r, p).block() == blk().shelf_mushroom
}

fn add_moss_hanger(r: &mut WorldGenRegion, rnd: &mut dyn Rng, s: &mut Sets, mut p: P) {
    let moss = blk().pale_hanging_moss.default_state();
    while is_air(r, (p.0, p.1 - 1, p.2)) && rnd.next_float() >= 0.5 {
        deco(r, s, p, blocks::set_bool(moss, "tip", false));
        p.1 -= 1;
    }
    deco(r, s, p, blocks::set_bool(moss, "tip", true));
}

impl Decorator {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, ctx: &DecoCtx, s: &mut Sets) {
        let b = blk();
        match self {
            Decorator::TrunkVine => {
                for &p in &ctx.logs {
                    for (d, face) in [(Dir::West, "east"), (Dir::East, "west"), (Dir::North, "south"), (Dir::South, "north")] {
                        if rnd.next_int_bound(3) > 0 {
                            let q = add(p, d);
                            if is_air(r, q) {
                                place_vine(r, s, q, face);
                            }
                        }
                    }
                }
            }
            Decorator::LeaveVine(pr) => {
                for &p in &ctx.leaves {
                    for (d, face) in [(Dir::West, "east"), (Dir::East, "west"), (Dir::North, "south"), (Dir::South, "north")] {
                        if rnd.next_float() < *pr {
                            let q = add(p, d);
                            if is_air(r, q) {
                                add_hanging_vine(r, s, q, face);
                            }
                        }
                    }
                }
            }
            Decorator::Cocoa(pr) => {
                if rnd.next_float() >= *pr || ctx.logs.is_empty() {
                    return;
                }
                let tree_y = ctx.logs[0].1;
                for &p in ctx.logs.iter().filter(|p| p.1 - tree_y <= 2) {
                    for d in Dir::HORIZONTAL {
                        if rnd.next_float() <= 0.25 {
                            let o = d.opposite().step();
                            let c = (p.0 + o.0, p.1, p.2 + o.2);
                            if is_air(r, c) {
                                let age = rnd.next_int_bound(3);
                                let cs = blocks::set_int(b.cocoa.default_state(), "age", age);
                                deco(r, s, c, blocks::set(cs, "facing", d.name()));
                            }
                        }
                    }
                }
            }
            Decorator::Beehive(pr) => {
                if ctx.logs.is_empty() || rnd.next_float() >= *pr {
                    return;
                }
                let first_log = ctx.logs[0].1;
                let hive_y = if !ctx.leaves.is_empty() {
                    (ctx.leaves[0].1 - 1).max(first_log + 1)
                } else {
                    (first_log + 1 + rnd.next_int_bound(3)).min(ctx.logs[ctx.logs.len() - 1].1)
                };
                // SPAWN_DIRECTIONS: horizontal minus north (the opposite of the south worldgen facing).
                let mut spots: Vec<P> = ctx
                    .logs
                    .iter()
                    .filter(|p| p.1 == hive_y)
                    .flat_map(|p| [Dir::East, Dir::South, Dir::West].map(|d| add(*p, d)))
                    .collect();
                if spots.is_empty() {
                    return;
                }
                shuffle(&mut spots, rnd);
                let Some(&hive) = spots.iter().find(|p| is_air(r, **p) && is_air(r, add(**p, Dir::South))) else { return };
                deco(r, s, hive, blocks::set(b.bee_nest.default_state(), "facing", "south"));
                if let Some(be) = r.block_entity_mut(hive.0, hive.1, hive.2)
                    && be.id == Some("minecraft:beehive")
                {
                    let bees = 2 + rnd.next_int_bound(2);
                    for _ in 0..bees {
                        let ticks = rnd.next_int_bound(599);
                        be.extra.push(("bee_ticks_in_hive".into(), ticks.to_string()));
                    }
                }
            }
            Decorator::AlterGround(provider) => {
                let list = ctx.lowest_trunk_or_root();
                let Some(first) = list.first() else { return };
                let min_y = first.1;
                for &p in list.iter().filter(|p| p.1 == min_y) {
                    alter_circle(r, rnd, s, provider, (p.0 - 1, p.1, p.2 - 1));
                    alter_circle(r, rnd, s, provider, (p.0 + 2, p.1, p.2 - 1));
                    alter_circle(r, rnd, s, provider, (p.0 - 1, p.1, p.2 + 2));
                    alter_circle(r, rnd, s, provider, (p.0 + 2, p.1, p.2 + 2));
                    for _ in 0..5 {
                        let placement = rnd.next_int_bound(64);
                        let (xx, zz) = (placement % 8, placement / 8);
                        if xx == 0 || xx == 7 || zz == 0 || zz == 7 {
                            alter_circle(r, rnd, s, provider, (p.0 - 3 + xx, p.1, p.2 - 3 + zz));
                        }
                    }
                }
            }
            Decorator::AttachedToLeaves { probability, excl_xz, excl_y, provider, required_empty, directions } => {
                let mut blacklist: HashSet<P> = HashSet::new();
                let mut leaves = ctx.leaves.clone();
                shuffle(&mut leaves, rnd);
                for leaf in leaves {
                    let d = directions[rnd.next_int_bound(directions.len() as i32) as usize];
                    let at = add(leaf, d);
                    if !blacklist.contains(&at)
                        && rnd.next_float() < *probability
                        && (1..=*required_empty).all(|i| is_air(r, add_n(leaf, d, i)))
                    {
                        for x in at.0 - excl_xz..=at.0 + excl_xz {
                            for y in at.1 - excl_y..=at.1 + excl_y {
                                for z in at.2 - excl_xz..=at.2 + excl_xz {
                                    blacklist.insert((x, y, z));
                                }
                            }
                        }
                        let v = provider.get_state(r, rnd, at.0, at.1, at.2);
                        deco(r, s, at, v);
                    }
                }
            }
            Decorator::AttachedToLogs { probability, provider, directions } => {
                let mut logs = ctx.logs.clone();
                shuffle(&mut logs, rnd);
                for log in logs {
                    let d = directions[rnd.next_int_bound(directions.len() as i32) as usize];
                    let at = add(log, d);
                    if rnd.next_float() <= *probability && is_air(r, at) {
                        let v = provider.get_state(r, rnd, at.0, at.1, at.2);
                        deco(r, s, at, v);
                    }
                }
            }
            Decorator::PlaceOnGround { tries, radius, height, provider } => {
                let list = ctx.lowest_trunk_or_root();
                let Some(&origin) = list.first() else { return };
                let min_y = origin.1;
                let (mut min_x, mut max_x, mut min_z, mut max_z) = (origin.0, origin.0, origin.2, origin.2);
                for p in list.iter().filter(|p| p.1 == min_y) {
                    min_x = min_x.min(p.0);
                    max_x = max_x.max(p.0);
                    min_z = min_z.min(p.2);
                    max_z = max_z.max(p.2);
                }
                let bb = BoundingBox::new(min_x - radius, min_y - height, min_z - radius, max_x + radius, min_y + height, max_z + radius);
                for _ in 0..*tries {
                    let x = rnd.next_int_between_inclusive(bb.min_x, bb.max_x);
                    let y = rnd.next_int_between_inclusive(bb.min_y, bb.max_y);
                    let z = rnd.next_int_between_inclusive(bb.min_z, bb.max_z);
                    let above = st(r, (x, y + 1, z));
                    if (above.is_air() || above.block() == b.vine)
                        && blocks::is_solid_render(st(r, (x, y, z)))
                        && r.height(Hm::MotionBlockingNoLeaves, x, z) <= y + 1
                    {
                        let v = provider.get_state(r, rnd, x, y + 1, z);
                        deco(r, s, (x, y + 1, z), v);
                    }
                }
            }
            Decorator::PaleMoss { leaves, trunk, ground, patch } => {
                let mut logs = ctx.logs.clone();
                shuffle(&mut logs, rnd);
                if logs.is_empty() {
                    return;
                }
                // Collections.min: the first element with the smallest y.
                let mut origin = logs[0];
                for p in &logs {
                    if p.1 < origin.1 {
                        origin = *p;
                    }
                }
                if rnd.next_float() < *ground
                    && let Some(f) = patch
                {
                    f.place(r, rnd, (origin.0, origin.1 + 1, origin.2));
                }
                for &p in &ctx.logs {
                    if rnd.next_float() < *trunk {
                        let down = (p.0, p.1 - 1, p.2);
                        if is_air(r, down) {
                            add_moss_hanger(r, rnd, s, down);
                        }
                    }
                }
                for &p in &ctx.leaves {
                    if rnd.next_float() < *leaves {
                        let down = (p.0, p.1 - 1, p.2);
                        if is_air(r, down) {
                            add_moss_hanger(r, rnd, s, down);
                        }
                    }
                }
            }
            Decorator::CreakingHeart(pr) => {
                if ctx.logs.is_empty() || rnd.next_float() >= *pr {
                    return;
                }
                let mut spots = ctx.logs.clone();
                shuffle(&mut spots, rnd);
                let tags = r.tags();
                let found = spots.into_iter().find(|p| Dir::ALL.iter().all(|d| tags.is(st(r, add(*p, *d)), T::Logs)));
                if let Some(p) = found {
                    let h = blocks::set(b.creaking_heart.default_state(), "creaking_heart_state", "dormant");
                    deco(r, s, p, blocks::set_bool(h, "natural", true));
                }
            }
            Decorator::ShelfMushroom(pr) => {
                if rnd.next_float() >= *pr || ctx.logs.is_empty() {
                    return;
                }
                let logs = &ctx.logs;
                let (first, last) = (logs[0], logs[logs.len() - 1]);
                if first.1 == last.1 {
                    // placeOnFallenLog
                    let dirs = if first.0 != last.0 { [Dir::North, Dir::South] } else { [Dir::East, Dir::West] };
                    for &p in logs {
                        for facing in dirs {
                            if rnd.next_float() <= 0.25 {
                                let (fx, _, fz) = facing.step();
                                let m = (p.0 + fx, p.1, p.2 + fz);
                                if shelf_replaceable(r, m)
                                    && !Dir::HORIZONTAL.iter().any(|d| has_shelf_mushroom(r, add(m, *d)))
                                    && !Dir::HORIZONTAL.iter().any(|d| has_shelf_mushroom(r, add(p, *d)))
                                {
                                    place_shelf_mushroom(r, rnd, s, m, facing);
                                }
                            }
                        }
                    }
                } else {
                    // placeOnStandingTree
                    let f0 = random_horizontal(rnd);
                    let dirs = [f0, f0.clockwise()];
                    let base_y = first.1;
                    for &p in logs {
                        let dy = p.1 - base_y;
                        if !(1..=4).contains(&dy) {
                            continue;
                        }
                        for facing in dirs {
                            if rnd.next_float() > 0.25 {
                                continue;
                            }
                            let (fx, _, fz) = facing.step();
                            let m = (p.0 + fx, p.1, p.2 + fz);
                            if shelf_replaceable(r, m) && !has_shelf_mushroom(r, (m.0, m.1 - 1, m.2)) {
                                place_shelf_mushroom(r, rnd, s, m, facing);
                                break;
                            }
                        }
                    }
                }
            }
        }
    }
}

/// `AlterGroundDecorator.placeCircle` + `placeBlockAt`.
fn alter_circle(r: &mut WorldGenRegion, rnd: &mut dyn Rng, s: &mut Sets, provider: &Provider, c: P) {
    for xx in -2i32..=2 {
        for zz in -2i32..=2 {
            if xx.abs() == 2 && zz.abs() == 2 {
                continue;
            }
            let p = (c.0 + xx, c.1, c.2 + zz);
            let mut dy = 2;
            while dy >= -3 {
                let cur = (p.0, p.1 + dy, p.2);
                if let Some(v) = provider.get_optional_state(r, rnd, cur.0, cur.1, cur.2) {
                    deco(r, s, cur, v);
                    break;
                }
                if !is_air(r, cur) && dy < 0 {
                    break;
                }
                dy -= 1;
            }
        }
    }
}

// ------------------------------------------------------------------------------- the feature

pub struct Tree {
    trunk_provider: Arc<Provider>,
    trunk: TrunkPlacer,
    foliage_provider: Arc<Provider>,
    foliage: FoliagePlacer,
    roots: Option<MangroveRoots>,
    size: FeatureSize,
    decorators: Vec<Decorator>,
    ignore_vines: bool,
    below_trunk: Arc<Provider>,
}

impl Tree {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        let decorators = match get(v, "decorators")?.as_array() {
            Some(a) => a.iter().map(|d| Decorator::parse(l, d)).collect::<PResult<Vec<_>>>()?,
            None => return err("decorators must be a list"),
        };
        Ok(Tree {
            trunk_provider: l.provider(get(v, "trunk_provider")?)?,
            trunk: TrunkPlacer::parse(l, get(v, "trunk_placer")?)?,
            foliage_provider: l.provider(get(v, "foliage_provider")?)?,
            foliage: FoliagePlacer::parse(get(v, "foliage_placer")?)?,
            roots: match v.get("root_placer") {
                Some(rp) => Some(MangroveRoots::parse(l, rp)?),
                None => None,
            },
            size: FeatureSize::parse(get(v, "minimum_size")?)?,
            decorators,
            ignore_vines: opt_bool(v, "ignore_vines", false)?,
            below_trunk: l.provider(get(v, "below_trunk_provider")?)?,
        })
    }

    fn place_below_trunk(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, s: &mut Sets, p: P) {
        if let Some(v) = self.below_trunk.get_optional_state(r, rnd, p.0, p.1, p.2) {
            put(r, &mut s.trunks, p, v);
        }
    }

    /// `TrunkPlacer.placeLog` with an optional `trySetValue(AXIS, axis)` modifier.
    fn place_log(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, s: &mut Sets, p: P, axis: Option<&'static str>) -> bool {
        if !self.trunk.valid_tree_pos(r, p) {
            return false;
        }
        let mut v = self.trunk_provider.get_state(r, rnd, p.0, p.1, p.2);
        if let Some(a) = axis {
            v = try_set(v, "axis", a);
        }
        put(r, &mut s.trunks, p, v);
        true
    }

    fn place_log_if_free(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, s: &mut Sets, p: P) {
        if self.trunk.is_free(r, p) {
            self.place_log(r, rnd, s, p, None);
        }
    }

    fn max_free_tree_height(&self, r: &WorldGenRegion, max_height: i32, pos: P) -> i32 {
        let vine = blk().vine;
        for y in 0..=max_height + 1 {
            let rad = self.size.size_at(max_height, y);
            for x in -rad..=rad {
                for z in -rad..=rad {
                    let p = (pos.0 + x, pos.1 + y, pos.2 + z);
                    if !self.trunk.is_free(r, p) || (!self.ignore_vines && st(r, p).block() == vine) {
                        return y - 2;
                    }
                }
            }
        }
        max_height
    }

    fn do_place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: P, s: &mut Sets) -> bool {
        let tree_height = self.trunk.tree_height(rnd);
        let foliage_height = self.foliage.foliage_height(rnd, tree_height);
        let trunk_height = tree_height - foliage_height;
        let leaf_radius = self.foliage.foliage_radius(rnd, trunk_height);
        let trunk_origin = match &self.roots {
            Some(rp) => (o.0, o.1 + rp.trunk_offset_y.sample(rnd), o.2),
            None => o,
        };
        let min_y = o.1.min(trunk_origin.1);
        let max_y = o.1.max(trunk_origin.1) + tree_height + 1;
        if min_y < r.min_y() + 1 || max_y > r.max_y() + 1 {
            return false;
        }
        let clipped = self.max_free_tree_height(r, tree_height, trunk_origin);
        if !(clipped >= tree_height || self.size.min_clipped().is_some_and(|m| clipped >= m)) {
            return false;
        }
        if let Some(rp) = &self.roots
            && !rp.place_roots(r, rnd, s, o, trunk_origin)
        {
            return false;
        }
        let atts = self.place_trunk(r, rnd, s, clipped, trunk_origin);
        for a in atts {
            self.create_foliage(r, rnd, s, clipped, &a, foliage_height, leaf_radius);
        }
        true
    }

    // ------------------------------------------------------------------- trunks

    fn place_trunk(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, s: &mut Sets, h: i32, o: P) -> Vec<Attachment> {
        let below = (o.0, o.1 - 1, o.2);
        match &self.trunk.kind {
            TrunkKind::Straight => {
                self.place_below_trunk(r, rnd, s, below);
                for y in 0..h {
                    self.place_log(r, rnd, s, (o.0, o.1 + y, o.2), None);
                }
                vec![att((o.0, o.1 + h, o.2), 0, false)]
            }
            TrunkKind::Forking => {
                self.place_below_trunk(r, rnd, s, below);
                let mut out = Vec::new();
                let lean = random_horizontal(rnd);
                let lean_height = h - rnd.next_int_bound(4) - 1;
                let mut lean_steps = 3 - rnd.next_int_bound(3);
                let (mut tx, mut tz) = (o.0, o.2);
                let mut ey: Option<i32> = None;
                for yo in 0..h {
                    let yy = o.1 + yo;
                    if yo >= lean_height && lean_steps > 0 {
                        tx += lean.step().0;
                        tz += lean.step().2;
                        lean_steps -= 1;
                    }
                    if self.place_log(r, rnd, s, (tx, yy, tz), None) {
                        ey = Some(yy + 1);
                    }
                }
                if let Some(e) = ey {
                    out.push(att((tx, e, tz), 1, false));
                }
                let (mut tx, mut tz) = (o.0, o.2);
                let branch = random_horizontal(rnd);
                if branch != lean {
                    let branch_pos = lean_height - rnd.next_int_bound(2) - 1;
                    let mut steps = 1 + rnd.next_int_bound(3);
                    let mut ey: Option<i32> = None;
                    let mut yo = branch_pos;
                    while yo < h && steps > 0 {
                        if yo >= 1 {
                            let yy = o.1 + yo;
                            tx += branch.step().0;
                            tz += branch.step().2;
                            if self.place_log(r, rnd, s, (tx, yy, tz), None) {
                                ey = Some(yy + 1);
                            }
                        }
                        yo += 1;
                        steps -= 1;
                    }
                    if let Some(e) = ey {
                        out.push(att((tx, e, tz), 0, false));
                    }
                }
                out
            }
            TrunkKind::Giant => self.giant_trunk(r, rnd, s, h, o),
            TrunkKind::MegaJungle => {
                let mut out = self.giant_trunk(r, rnd, s, h, o);
                let mut bh = h - 2 - rnd.next_int_bound(4);
                while bh > h / 2 {
                    let angle = rnd.next_float() * std::f32::consts::TAU;
                    let (mut bx, mut bz) = (0, 0);
                    for b in 0..5 {
                        bx = (1.5f32 + crate::carver::cos(angle as f64) * b as f32) as i32;
                        bz = (1.5f32 + crate::carver::sin(angle as f64) * b as f32) as i32;
                        self.place_log(r, rnd, s, (o.0 + bx, o.1 + bh - 3 + b / 2, o.2 + bz), None);
                    }
                    out.push(att((o.0 + bx, o.1 + bh, o.2 + bz), -2, false));
                    bh -= 2 + rnd.next_int_bound(4);
                }
                out
            }
            TrunkKind::DarkOak => {
                let mut out = Vec::new();
                self.place_below_trunk(r, rnd, s, below);
                self.place_below_trunk(r, rnd, s, (below.0 + 1, below.1, below.2));
                self.place_below_trunk(r, rnd, s, (below.0, below.1, below.2 + 1));
                self.place_below_trunk(r, rnd, s, (below.0 + 1, below.1, below.2 + 1));
                let lean = random_horizontal(rnd);
                let lean_height = h - rnd.next_int_bound(4);
                let mut lean_steps = 2 - rnd.next_int_bound(3);
                let (x, y, z) = o;
                let (mut tx, mut tz) = (x, z);
                let ey = y + h - 1;
                for dy in 0..h {
                    if dy >= lean_height && lean_steps > 0 {
                        tx += lean.step().0;
                        tz += lean.step().2;
                        lean_steps -= 1;
                    }
                    let p = (tx, y + dy, tz);
                    let ps = st(r, p);
                    if ps.is_air() || r.tags().is(ps, T::Leaves) {
                        self.place_log(r, rnd, s, p, None);
                        self.place_log(r, rnd, s, (p.0 + 1, p.1, p.2), None);
                        self.place_log(r, rnd, s, (p.0, p.1, p.2 + 1), None);
                        self.place_log(r, rnd, s, (p.0 + 1, p.1, p.2 + 1), None);
                    }
                }
                out.push(att((tx, ey, tz), 0, true));
                for ox in -1..=2 {
                    for oz in -1..=2 {
                        if (!(0..=1).contains(&ox) || !(0..=1).contains(&oz)) && rnd.next_int_bound(3) <= 0 {
                            let length = rnd.next_int_bound(3) + 2;
                            for by in 0..length {
                                self.place_log(r, rnd, s, (x + ox, ey - by - 1, z + oz), None);
                            }
                            out.push(att((x + ox, ey, z + oz), 0, false));
                        }
                    }
                }
                out
            }
            TrunkKind::Fancy => self.fancy_trunk(r, rnd, s, h, o),
            TrunkKind::Bending { min_height_for_leaves, bend_length } => {
                let dir = random_horizontal(rnd);
                let log_height = h - 1;
                let mut p = o;
                self.place_below_trunk(r, rnd, s, below);
                let mut out = Vec::new();
                for i in 0..=log_height {
                    if i + 1 >= log_height + rnd.next_int_bound(2) {
                        p = add(p, dir);
                    }
                    if valid_tree_pos(r, p) {
                        self.place_log(r, rnd, s, p, None);
                    }
                    if i >= *min_height_for_leaves {
                        out.push(att(p, 0, false));
                    }
                    p.1 += 1;
                }
                let len = bend_length.sample(rnd);
                for _ in 0..=len {
                    if valid_tree_pos(r, p) {
                        self.place_log(r, rnd, s, p, None);
                    }
                    out.push(att(p, 0, false));
                    p = add(p, dir);
                }
                out
            }
            TrunkKind::UpwardsBranching { extra_branch_steps, branch_prob, extra_branch_length, .. } => {
                let mut out = Vec::new();
                for hp in 0..h {
                    let cur = o.1 + hp;
                    if self.place_log(r, rnd, s, (o.0, cur, o.2), None) && hp < h - 1 && rnd.next_float() < *branch_prob {
                        let dir = random_horizontal(rnd);
                        let len = extra_branch_length.sample(rnd);
                        let branch_pos = 0.max(len - extra_branch_length.sample(rnd) - 1);
                        let steps = extra_branch_steps.sample(rnd);
                        self.upwards_branch(r, rnd, s, h, &mut out, (o.0, cur, o.2), cur, dir, branch_pos, steps);
                    }
                    if hp == h - 1 {
                        out.push(att((o.0, cur + 1, o.2), 0, false));
                    }
                }
                out
            }
            TrunkKind::Cherry { branch_count, horizontal_length, start, end } => {
                self.place_below_trunk(r, rnd, s, below);
                let first = 0.max(h - 1 + rnd.next_int_between_inclusive(start.0, start.1));
                let mut second = 0.max(h - 1 + rnd.next_int_between_inclusive(start.0, start.1 - 1));
                if second >= first {
                    second += 1;
                }
                let count = branch_count.sample(rnd);
                let middle = count == 3;
                let both = count >= 2;
                let trunk_height = if middle {
                    h
                } else if both {
                    first.max(second) + 1
                } else {
                    first + 1
                };
                for y in 0..trunk_height {
                    self.place_log(r, rnd, s, (o.0, o.1 + y, o.2), None);
                }
                let mut out = Vec::new();
                if middle {
                    out.push(att((o.0, o.1 + trunk_height, o.2), 0, false));
                }
                let dir = random_horizontal(rnd);
                let sideways = dir.axis_name();
                out.push(self.cherry_branch(r, rnd, s, h, o, sideways, dir, first, first < trunk_height - 1, horizontal_length, end));
                if both {
                    out.push(self.cherry_branch(
                        r,
                        rnd,
                        s,
                        h,
                        o,
                        sideways,
                        dir.opposite(),
                        second,
                        second < trunk_height - 1,
                        horizontal_length,
                        end,
                    ));
                }
                out
            }
            TrunkKind::Poplar { above_branches, branch_amount } => {
                self.place_below_trunk(r, rnd, s, below);
                let up_to = h - above_branches.sample(rnd);
                for y in 0..h {
                    self.place_log(r, rnd, s, (o.0, o.1 + y, o.2), None);
                    // Direction.allShuffled(random) filtered to horizontals.
                    let mut all = Dir::ALL;
                    shuffle(&mut all, rnd);
                    let dirs: Vec<Dir> = all.into_iter().filter(|d| d.is_horizontal()).collect();
                    if up_to - 1 == y {
                        let n = branch_amount.sample(rnd);
                        for d in dirs.iter().take(n.max(0) as usize) {
                            self.place_log(r, rnd, s, add((o.0, o.1 + y, o.2), *d), Some(d.axis_name()));
                        }
                    }
                }
                vec![att((o.0, o.1 + up_to, o.2), 0, false)]
            }
        }
    }

    fn giant_trunk(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, s: &mut Sets, h: i32, o: P) -> Vec<Attachment> {
        let b = (o.0, o.1 - 1, o.2);
        self.place_below_trunk(r, rnd, s, b);
        self.place_below_trunk(r, rnd, s, (b.0 + 1, b.1, b.2));
        self.place_below_trunk(r, rnd, s, (b.0, b.1, b.2 + 1));
        self.place_below_trunk(r, rnd, s, (b.0 + 1, b.1, b.2 + 1));
        for hh in 0..h {
            self.place_log_if_free(r, rnd, s, (o.0, o.1 + hh, o.2));
            if hh < h - 1 {
                self.place_log_if_free(r, rnd, s, (o.0 + 1, o.1 + hh, o.2));
                self.place_log_if_free(r, rnd, s, (o.0 + 1, o.1 + hh, o.2 + 1));
                self.place_log_if_free(r, rnd, s, (o.0, o.1 + hh, o.2 + 1));
            }
        }
        vec![att((o.0, o.1 + h, o.2), 0, true)]
    }

    #[allow(clippy::too_many_arguments)]
    fn upwards_branch(
        &self,
        r: &mut WorldGenRegion,
        rnd: &mut dyn Rng,
        s: &mut Sets,
        h: i32,
        out: &mut Vec<Attachment>,
        log: P,
        cur: i32,
        dir: Dir,
        branch_pos: i32,
        mut steps: i32,
    ) {
        let mut along = cur + branch_pos;
        let (mut lx, mut lz) = (log.0, log.2);
        let mut idx = branch_pos;
        while idx < h && steps > 0 {
            if idx >= 1 {
                let ph = cur + idx;
                lx += dir.step().0;
                lz += dir.step().2;
                along = ph;
                if self.place_log(r, rnd, s, (lx, ph, lz), None) {
                    along = ph + 1;
                }
                out.push(att((lx, ph, lz), 0, false));
            }
            idx += 1;
            steps -= 1;
        }
        if along - cur > 1 {
            let fp = (lx, along, lz);
            out.push(att(fp, 0, false));
            out.push(att((fp.0, fp.1 - 2, fp.2), 0, false));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn cherry_branch(
        &self,
        r: &mut WorldGenRegion,
        rnd: &mut dyn Rng,
        s: &mut Sets,
        h: i32,
        o: P,
        sideways: &'static str,
        dir: Dir,
        offset: i32,
        middle_continues: bool,
        horizontal_length: &IntProvider,
        end: &IntProvider,
    ) -> Attachment {
        let mut log = (o.0, o.1 + offset, o.2);
        let end_off = h - 1 + end.sample(rnd);
        let extend = middle_continues || end_off < offset;
        let dist = horizontal_length.sample(rnd) + if extend { 1 } else { 0 };
        let e = add_n(o, dir, dist);
        let end_pos = (e.0, e.1 + end_off, e.2);
        let steps = if extend { 2 } else { 1 };
        for _ in 0..steps {
            log = add(log, dir);
            self.place_log(r, rnd, s, log, Some(sideways));
        }
        let vertical = if end_pos.1 > log.1 { Dir::Up } else { Dir::Down };
        loop {
            let distance = (log.0 - end_pos.0).abs() + (log.1 - end_pos.1).abs() + (log.2 - end_pos.2).abs();
            if distance == 0 {
                return att((end_pos.0, end_pos.1 + 1, end_pos.2), 0, false);
            }
            let chance = (end_pos.1 - log.1).abs() as f32 / distance as f32;
            let grow_vertically = rnd.next_float() < chance;
            log = add(log, if grow_vertically { vertical } else { dir });
            self.place_log(r, rnd, s, log, if grow_vertically { None } else { Some(sideways) });
        }
    }

    fn fancy_trunk(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, s: &mut Sets, tree_height: i32, o: P) -> Vec<Attachment> {
        let height = tree_height + 2;
        let trunk_height = (height as f64 * 0.618).floor() as i32;
        self.place_below_trunk(r, rnd, s, (o.0, o.1 - 1, o.2));
        let hh = height as f64 / 13.0;
        // Math.min(1, Mth.floor(1.382 + Math.pow(1.0 * height / 13.0, 2.0)))
        let clusters_per_y = 1.min((1.382 + hh * hh).floor() as i32);
        let trunk_top = o.1 + trunk_height;
        let mut relative_y = height - 5;
        // (attachment position, branch base y)
        let mut coords: Vec<(P, i32)> = vec![((o.0, o.1 + relative_y, o.2), trunk_top)];
        while relative_y >= 0 {
            let shape = fancy_tree_shape(height, relative_y);
            // Java `!(treeShape < 0.0F)` (NaN passes)
            #[allow(clippy::neg_cmp_op_on_partial_ord)]
            let usable = !(shape < 0.0);
            if usable {
                for _ in 0..clusters_per_y {
                    let radius = 1.0 * shape as f64 * (rnd.next_float() as f64 + 0.328);
                    let angle = (rnd.next_float() * 2.0f32) as f64 * std::f64::consts::PI;
                    let x = radius * angle.sin() + 0.5;
                    let z = radius * angle.cos() + 0.5;
                    let check_start = (o.0 + x.floor() as i32, o.1 + relative_y - 1, o.2 + z.floor() as i32);
                    let check_end = (check_start.0, check_start.1 + 5, check_start.2);
                    if self.make_limb(r, rnd, s, check_start, check_end, false) {
                        let dx = o.0 - check_start.0;
                        let dz = o.2 - check_start.2;
                        let branch_height = check_start.1 as f64 - ((dx * dx + dz * dz) as f64).sqrt() * 0.381;
                        let branch_top = if branch_height > trunk_top as f64 { trunk_top } else { branch_height as i32 };
                        let base = (o.0, branch_top, o.2);
                        if self.make_limb(r, rnd, s, base, check_start, false) {
                            coords.push((check_start, base.1));
                        }
                    }
                }
            }
            relative_y -= 1;
        }
        self.make_limb(r, rnd, s, o, (o.0, o.1 + trunk_height, o.2), true);
        // makeBranches
        for &(pos, branch_base) in &coords {
            let base = (o.0, branch_base, o.2);
            if base != pos && fancy_trim(height, branch_base - o.1) {
                self.make_limb(r, rnd, s, base, pos, true);
            }
        }
        coords.iter().filter(|(_, bb)| fancy_trim(height, bb - o.1)).map(|(p, _)| att(*p, 0, false)).collect()
    }

    fn make_limb(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, s: &mut Sets, start: P, end: P, do_place: bool) -> bool {
        if !do_place && start == end {
            return true;
        }
        let d = (end.0 - start.0, end.1 - start.1, end.2 - start.2);
        let steps = d.0.abs().max(d.1.abs().max(d.2.abs()));
        let dx = d.0 as f32 / steps as f32;
        let dy = d.1 as f32 / steps as f32;
        let dz = d.2 as f32 / steps as f32;
        for i in 0..=steps {
            let fi = i as f32;
            let p = (
                start.0 + (0.5f32 + fi * dx).floor() as i32,
                start.1 + (0.5f32 + fi * dy).floor() as i32,
                start.2 + (0.5f32 + fi * dz).floor() as i32,
            );
            if do_place {
                let xd = (p.0 - start.0).abs();
                let zd = (p.2 - start.2).abs();
                let m = xd.max(zd);
                let axis = if m > 0 { if xd == m { "x" } else { "z" } } else { "y" };
                self.place_log(r, rnd, s, p, Some(axis));
            } else if !self.trunk.is_free(r, p) {
                return false;
            }
        }
        true
    }

    // ------------------------------------------------------------------- foliage

    fn try_place_leaf(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, s: &mut Sets, p: P) -> bool {
        let here = st(r, p);
        if blocks::get_bool(here, "persistent") || !valid_tree_pos(r, p) {
            return false;
        }
        let mut f = self.foliage_provider.get_state(r, rnd, p.0, p.1, p.2);
        if blocks::has_prop(f, "waterlogged") {
            f = blocks::set_bool(f, "waterlogged", is_water_source(st(r, p)));
        }
        put(r, &mut s.foliage, p, f);
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn leaves_row(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, s: &mut Sets, origin: P, cr: i32, y: i32, double: bool) {
        let off = if double { 1 } else { 0 };
        for dx in -cr..=cr + off {
            for dz in -cr..=cr + off {
                if !self.foliage.skip_signed(rnd, dx, y, dz, cr, double) {
                    self.try_place_leaf(r, rnd, s, (origin.0 + dx, origin.1 + y, origin.2 + dz));
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn leaves_row_hanging(
        &self,
        r: &mut WorldGenRegion,
        rnd: &mut dyn Rng,
        s: &mut Sets,
        origin: P,
        cr: i32,
        y: i32,
        double: bool,
        chance: f32,
        ext_chance: f32,
    ) {
        self.leaves_row(r, rnd, s, origin, cr, y, double);
        let off = if double { 1 } else { 0 };
        let log = (origin.0, origin.1 - 1, origin.2);
        for along in Dir::HORIZONTAL {
            let to_edge = along.clockwise();
            let positive = matches!(to_edge, Dir::East | Dir::South);
            let off_to_edge = if positive { cr + off } else { cr };
            let mut p = (origin.0, origin.1 + y - 1, origin.2);
            p = add_n(p, to_edge, off_to_edge);
            p = add_n(p, along, -cr);
            let mut i = -cr;
            while i < cr + off {
                let leaves_above = s.foliage.contains((p.0, p.1 + 1, p.2));
                if leaves_above && self.try_place_extension(r, rnd, s, chance, log, p) {
                    self.try_place_extension(r, rnd, s, ext_chance, log, (p.0, p.1 - 1, p.2));
                }
                i += 1;
                p = add(p, along);
            }
        }
    }

    fn try_place_extension(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, s: &mut Sets, chance: f32, log: P, p: P) -> bool {
        let dist = (p.0 - log.0).abs() + (p.1 - log.1).abs() + (p.2 - log.2).abs();
        if dist >= 7 {
            return false;
        }
        if rnd.next_float() > chance {
            return false;
        }
        self.try_place_leaf(r, rnd, s, p)
    }

    #[allow(clippy::too_many_arguments)]
    fn create_foliage(
        &self,
        r: &mut WorldGenRegion,
        rnd: &mut dyn Rng,
        s: &mut Sets,
        tree_height: i32,
        a: &Attachment,
        foliage_height: i32,
        leaf_radius: i32,
    ) {
        let _ = tree_height;
        let offset = self.foliage.offset.sample(rnd);
        let fh = foliage_height + a.height_offset;
        match &self.foliage.kind {
            FoliageKind::Blob(_) => {
                let mut yo = offset;
                while yo >= offset - fh {
                    let cr = (leaf_radius + a.radius_offset - 1 - yo / 2).max(0);
                    self.leaves_row(r, rnd, s, a.pos, cr, yo, a.double);
                    yo -= 1;
                }
            }
            FoliageKind::Bush(_) => {
                let mut yo = offset;
                while yo >= offset - fh {
                    let cr = leaf_radius + a.radius_offset - 1 - yo;
                    self.leaves_row(r, rnd, s, a.pos, cr, yo, a.double);
                    yo -= 1;
                }
            }
            FoliageKind::Fancy(_) => {
                let mut yo = offset;
                while yo >= offset - foliage_height {
                    let cr = leaf_radius + if yo != offset && yo != offset - foliage_height { 1 } else { 0 };
                    self.leaves_row(r, rnd, s, a.pos, cr, yo, a.double);
                    yo -= 1;
                }
            }
            FoliageKind::Acacia => {
                let fp = (a.pos.0, a.pos.1 + offset, a.pos.2);
                self.leaves_row(r, rnd, s, fp, leaf_radius + a.radius_offset, -1 - fh, a.double);
                self.leaves_row(r, rnd, s, fp, leaf_radius - 1, -fh, a.double);
                self.leaves_row(r, rnd, s, fp, leaf_radius + a.radius_offset - 1, 0, a.double);
            }
            FoliageKind::DarkOak => {
                let p = (a.pos.0, a.pos.1 + offset, a.pos.2);
                if a.double {
                    self.leaves_row(r, rnd, s, p, leaf_radius + 2, -1, true);
                    self.leaves_row(r, rnd, s, p, leaf_radius + 3, 0, true);
                    self.leaves_row(r, rnd, s, p, leaf_radius + 2, 1, true);
                    if rnd.next_bool() {
                        self.leaves_row(r, rnd, s, p, leaf_radius, 2, true);
                    }
                } else {
                    self.leaves_row(r, rnd, s, p, leaf_radius + 2, -1, false);
                    self.leaves_row(r, rnd, s, p, leaf_radius + 1, 0, false);
                }
            }
            FoliageKind::Spruce(_) => {
                let mut cr = rnd.next_int_bound(2);
                let mut max_r = 1;
                let mut min_r = 0;
                let mut yo = offset;
                while yo >= -fh {
                    self.leaves_row(r, rnd, s, a.pos, cr, yo, a.double);
                    if cr >= max_r {
                        cr = min_r;
                        min_r = 1;
                        max_r = (max_r + 1).min(leaf_radius + a.radius_offset);
                    } else {
                        cr += 1;
                    }
                    yo -= 1;
                }
            }
            FoliageKind::Pine(_) => {
                let mut cr = 0;
                let mut yo = offset;
                while yo >= offset - fh {
                    self.leaves_row(r, rnd, s, a.pos, cr, yo, a.double);
                    if cr >= 1 && yo == offset - fh + 1 {
                        cr -= 1;
                    } else if cr < leaf_radius + a.radius_offset {
                        cr += 1;
                    }
                    yo -= 1;
                }
            }
            FoliageKind::MegaPine(_) => {
                let fp = a.pos;
                let mut prev = 0;
                let mut yy = fp.1 - fh + offset;
                while yy <= fp.1 + offset {
                    let yo = fp.1 - yy;
                    let smooth = leaf_radius + a.radius_offset + (yo as f32 / fh as f32 * 3.5f32).floor() as i32;
                    let jagged = if yo > 0 && smooth == prev && (yy & 1) == 0 { smooth + 1 } else { smooth };
                    self.leaves_row(r, rnd, s, (fp.0, yy, fp.2), jagged, 0, a.double);
                    prev = smooth;
                    yy += 1;
                }
            }
            FoliageKind::MegaJungle(_) => {
                let leaf_height = (if a.double { foliage_height } else { 1 + rnd.next_int_bound(2) }) + a.height_offset;
                let mut yo = offset;
                while yo >= offset - leaf_height {
                    let cr = leaf_radius + a.radius_offset + 1 - yo;
                    self.leaves_row(r, rnd, s, a.pos, cr, yo, a.double);
                    yo -= 1;
                }
            }
            FoliageKind::RandomSpread { attempts, .. } => {
                let o = a.pos;
                for _ in 0..*attempts {
                    let x = rnd.next_int_bound(leaf_radius) - rnd.next_int_bound(leaf_radius);
                    let y = rnd.next_int_bound(foliage_height) - rnd.next_int_bound(foliage_height);
                    let z = rnd.next_int_bound(leaf_radius) - rnd.next_int_bound(leaf_radius);
                    self.try_place_leaf(r, rnd, s, (o.0 + x, o.1 + y, o.2 + z));
                }
            }
            FoliageKind::Cherry { hanging, hanging_ext, .. } => {
                let fp = (a.pos.0, a.pos.1 + offset, a.pos.2);
                let cr = leaf_radius + a.radius_offset - 1;
                self.leaves_row(r, rnd, s, fp, cr - 2, fh - 3, a.double);
                self.leaves_row(r, rnd, s, fp, cr - 1, fh - 4, a.double);
                let mut y = fh - 5;
                while y >= 0 {
                    self.leaves_row(r, rnd, s, fp, cr, y, a.double);
                    y -= 1;
                }
                self.leaves_row_hanging(r, rnd, s, fp, cr, -1, a.double, *hanging, *hanging_ext);
                self.leaves_row_hanging(r, rnd, s, fp, cr - 1, -2, a.double, *hanging, *hanging_ext);
            }
            FoliageKind::Poplar { side_hole, .. } => {
                let fp = (a.pos.0, a.pos.1 + offset, a.pos.2);
                let cr = leaf_radius + a.radius_offset - 1;
                let flip = rnd.next_bool();
                let sh = *side_hole;
                self.poplar_row(r, rnd, s, fp, cr - 2, fh - 1, a.double, fh, flip, sh);
                self.poplar_row(r, rnd, s, fp, cr - 1, fh - 2, a.double, fh, flip, sh);
                self.poplar_row(r, rnd, s, fp, cr - 1, fh - 3, a.double, fh, flip, sh);
                let mut y = fh - 4;
                while y >= 1 {
                    self.poplar_row(r, rnd, s, fp, cr, y, a.double, fh, flip, sh);
                    y -= 1;
                }
                self.poplar_logs(r, rnd, s, fp, cr, fh - 4, a.double, fh, flip);
                self.poplar_row(r, rnd, s, fp, cr - 1, 0, a.double, fh, flip, sh);
                self.poplar_row(r, rnd, s, fp, (cr - 2).clamp(1, 2), -1, a.double, fh, flip, sh);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn poplar_row(
        &self,
        r: &mut WorldGenRegion,
        rnd: &mut dyn Rng,
        s: &mut Sets,
        origin: P,
        cr: i32,
        y: i32,
        double: bool,
        fh: i32,
        flip: bool,
        side_hole: f32,
    ) {
        let off = if double { 1 } else { 0 };
        for dx in -cr..=cr + off {
            for dz in -cr..=cr + off {
                let partial = poplar_partial(fh, y);
                let cut = poplar_corner_cut(dx, dz, cr, partial, flip);
                let (adx, adz) = (dx.abs(), dz.abs());
                let edge = adx == cr || adz == cr;
                let skip = if partial && edge {
                    true
                } else {
                    let extra = if rnd.next_float() <= side_hole { 1 } else { 0 };
                    !poplar_in_rhombus(cr, adx, adz, cut, extra)
                };
                if !skip {
                    self.try_place_leaf(r, rnd, s, (origin.0 + dx, origin.1 + y, origin.2 + dz));
                }
            }
        }
    }

    /// `PoplarFoliagePlacer.replaceLeavesWithLog`.
    #[allow(clippy::too_many_arguments)]
    fn poplar_logs(
        &self,
        r: &mut WorldGenRegion,
        rnd: &mut dyn Rng,
        s: &mut Sets,
        origin: P,
        cr: i32,
        y: i32,
        double: bool,
        fh: i32,
        flip: bool,
    ) {
        let off = if double { 1 } else { 0 };
        for dx in -cr..=cr + off {
            for dz in -cr..=cr + off {
                let (adx, adz) = (dx.abs(), dz.abs());
                let cut = poplar_corner_cut(dx, dz, cr, poplar_partial(fh, y), flip);
                if poplar_in_rhombus(cr, adx, adz, cut, 2) && ((adz == 0 && cr - adx >= 4) || (adx == 0 && cr - adz >= 4)) {
                    let p = (origin.0 + dx, origin.1 + y, origin.2 + dz);
                    let axis = if adz == 0 { "x" } else { "z" };
                    // tryPlaceLog: the foliage provider is sampled inside the state test.
                    let here = st(r, p);
                    let leaf = self.foliage_provider.get_state(r, rnd, p.0, p.1, p.2);
                    if here == leaf {
                        let log = try_set(self.trunk_provider.get_state(r, rnd, p.0, p.1, p.2), "axis", axis);
                        put(r, &mut s.foliage, p, log);
                    }
                }
            }
        }
    }
}

fn poplar_partial(fh: i32, y: i32) -> bool {
    fh - 1 == y || fh - 2 == y
}

fn poplar_corner_cut(dx: i32, dz: i32, cr: i32, partial: bool, flip: bool) -> i32 {
    let small = if flip { (dx > 0 && dz > 0) || (dz < 0 && dx < 0) } else { (dx > 0 && dz < 0) || (dz > 0 && dx < 0) };
    if small {
        cr - 1
    } else if partial {
        cr + 1
    } else {
        cr
    }
}

fn poplar_in_rhombus(cr: i32, adx: i32, adz: i32, cut: i32, extra: i32) -> bool {
    adx + adz <= cr * 2 - (cut + extra)
}

/// `FancyTrunkPlacer.treeShape` (float arithmetic).
fn fancy_tree_shape(height: i32, y: i32) -> f32 {
    if (y as f32) < height as f32 * 0.3f32 {
        return -1.0;
    }
    let radius = height as f32 / 2.0f32;
    let adjacent = radius - y as f32;
    let mut distance = (radius * radius - adjacent * adjacent).sqrt();
    if adjacent == 0.0 {
        distance = radius;
    } else if adjacent.abs() >= radius {
        return 0.0;
    }
    distance * 0.5f32
}

/// `FancyTrunkPlacer.trimBranches`: `localY >= height * 0.2` (double).
fn fancy_trim(height: i32, local_y: i32) -> bool {
    local_y as f64 >= height as f64 * 0.2
}

/// `TreeFeature.updateLeaves`: leaf distances by hash-ordered BFS buckets; returns the shape of
/// logs, leaves, decorations and roots for `updateShapeAtEdge`.
fn update_leaves(r: &mut WorldGenRegion, bb: &BoundingBox, logs: &JavaPosSet, decorations: &JavaPosSet, roots: &JavaPosSet) -> VoxelBits {
    let mut shape = VoxelBits::new(bb.x_span(), bb.y_span(), bb.z_span());
    let rel = |p: P| (p.0 - bb.min_x, p.1 - bb.min_y, p.2 - bb.min_z);
    for p in decorations.iter().chain(roots.iter()) {
        if bb.is_inside(p.0, p.1, p.2) {
            let q = rel(p);
            shape.fill(q.0, q.1, q.2);
        }
    }
    let mut to_check: Vec<JavaPosSet> = (0..7).map(|_| JavaPosSet::new()).collect();
    for p in logs.iter() {
        to_check[0].insert(p);
    }
    let mut sd: usize = 0;
    loop {
        while sd >= 7 || !to_check[sd].is_empty() {
            if sd >= 7 {
                return shape;
            }
            let Some(p) = to_check[sd].pop_first() else { break };
            if !bb.is_inside(p.0, p.1, p.2) {
                continue;
            }
            if sd != 0 {
                let cur = st(r, p);
                r.set_block(p.0, p.1, p.2, blocks::set_int(cur, "distance", sd as i32), FLAGS);
            }
            let q = rel(p);
            shape.fill(q.0, q.1, q.2);
            for d in Dir::ALL {
                let n = add(p, d);
                if !bb.is_inside(n.0, n.1, n.2) {
                    continue;
                }
                let nq = rel(n);
                if shape.is_full(nq.0, nq.1, nq.2) {
                    continue;
                }
                if let Some(dist) = optional_leaf_distance(r, st(r, n)) {
                    let nd = dist.min(sd as i32 + 1);
                    if nd < 7 {
                        to_check[nd as usize].insert(n);
                        sd = sd.min(nd as usize);
                    }
                }
            }
        }
        sd += 1;
    }
}

impl FeatureImpl for Tree {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        let mut s = Sets::default();
        if !self.do_place(r, rnd, o, &mut s) || (s.trunks.is_empty() && s.foliage.is_empty()) {
            return false;
        }
        if !self.decorators.is_empty() {
            let ctx = DecoCtx::new(&s);
            for d in &self.decorators {
                d.place(r, rnd, &ctx, &mut s);
            }
        }
        let mut bb: Option<BoundingBox> = None;
        for set in [&s.roots, &s.trunks, &s.foliage, &s.decorations] {
            for p in set.iter() {
                bb = Some(match bb {
                    None => BoundingBox::new(p.0, p.1, p.2, p.0, p.1, p.2),
                    Some(b) => b.encapsulate(p.0, p.1, p.2),
                });
            }
        }
        let Some(bb) = bb else { return false };
        let shape = update_leaves(r, &bb, &s.trunks, &s.decorations, &s.roots);
        update_shape_at_edge(r, 3, &shape, (bb.min_x, bb.min_y, bb.min_z));
        true
    }
}

// ------------------------------------------------------------------------------- fallen tree

/// vanilla `FallenTreeFeature` (stump + sideways log, each decorated through a
/// `TreeDecorator.Context` whose setter writes with flags 19).
pub struct FallenTree {
    trunk: Arc<Provider>,
    log_length: IntProvider,
    stump_decorators: Vec<Decorator>,
    log_decorators: Vec<Decorator>,
}

impl FallenTree {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<Self> {
        let decos = |key: &str| -> PResult<Vec<Decorator>> {
            match get(v, key)?.as_array() {
                Some(a) => a.iter().map(|d| Decorator::parse(l, d)).collect(),
                None => err(format!("{key} must be a list")),
            }
        };
        Ok(FallenTree {
            trunk: l.provider(get(v, "trunk_provider")?)?,
            log_length: IntProvider::parse_range(get(v, "log_length")?, 0, 16)?,
            stump_decorators: decos("stump_decorators")?,
            log_decorators: decos("log_decorators")?,
        })
    }

    fn over_solid_ground(r: &WorldGenRegion, p: P) -> bool {
        blocks::is_face_sturdy(st(r, (p.0, p.1 - 1, p.2)), Dir::Up, blocks::Support::Full)
    }

    fn place_log_block(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, p: P, axis: Option<&'static str>) -> P {
        let mut s = self.trunk.get_state(r, rnd, p.0, p.1, p.2);
        if let Some(a) = axis {
            s = try_set(s, "axis", a);
        }
        r.set_block(p.0, p.1, p.2, s, 3);
        super::f_patch::mark_above_for_post_processing(r, p.0, p.1, p.2);
        p
    }

    fn decorate(r: &mut WorldGenRegion, rnd: &mut dyn Rng, logs: Vec<P>, decorators: &[Decorator]) {
        if decorators.is_empty() {
            return;
        }
        let mut sorted = logs;
        sorted.sort_by_key(|p| p.1);
        let ctx = DecoCtx { logs: sorted, leaves: Vec::new(), roots: Vec::new() };
        let mut sink = Sets::default();
        for d in decorators {
            d.place(r, rnd, &ctx, &mut sink);
        }
    }
}

impl FeatureImpl for FallenTree {
    fn place(&self, r: &mut WorldGenRegion, rnd: &mut dyn Rng, o: (i32, i32, i32)) -> bool {
        let stump = self.place_log_block(r, rnd, o, None);
        Self::decorate(r, rnd, vec![stump], &self.stump_decorators);
        let dir = random_horizontal(rnd);
        let log_length = self.log_length.sample(rnd) - 2;
        let mut start = add_n(o, dir, 2 + rnd.next_int_bound(2));
        // setGroundHeightForFallenLogStartPos
        start.1 += 1;
        for _ in 0..6 {
            if valid_tree_pos(r, start) && Self::over_solid_ground(r, start) {
                break;
            }
            start.1 -= 1;
        }
        // canPlaceEntireFallenLog
        let mut p = start;
        let mut gap = 0;
        for _ in 0..log_length {
            if !valid_tree_pos(r, p) {
                return true;
            }
            if !Self::over_solid_ground(r, p) {
                gap += 1;
                if gap > 2 {
                    return true;
                }
            } else {
                gap = 0;
            }
            p = add(p, dir);
        }
        let mut logs = JavaPosSet::new();
        let mut p = start;
        for _ in 0..log_length {
            logs.insert(self.place_log_block(r, rnd, p, Some(dir.axis_name())));
            p = add(p, dir);
        }
        Self::decorate(r, rnd, logs.to_vec(), &self.log_decorators);
        true
    }
}
