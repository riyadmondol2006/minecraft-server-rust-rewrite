//! vanilla: `levelgen.blockpredicates.BlockPredicate` and all its types.

use std::sync::Arc;

use mc_data::{Block, BlockState};
use serde_json::Value;

use super::blocks::{self, Dir, FluidKind, Support};
use super::survive::can_survive;
use super::FeatureLoader;
use crate::density::parse::PResult;
use crate::density::DfError;
use crate::material::Anchor;
use crate::region::WorldGenRegion;
use crate::valueprov::{get, type_name};

fn err<T>(m: impl Into<String>) -> PResult<T> {
    Err(DfError(m.into()))
}

/// A set of blocks (`HolderSet<Block>`), dense over block ids.
#[derive(Clone, Debug)]
pub struct BlockList {
    pub list: Vec<Block>,
    bits: Arc<Vec<bool>>,
}

impl BlockList {
    pub fn from_list(list: Vec<Block>) -> Self {
        let mut bits = vec![false; Block::COUNT];
        for b in &list {
            bits[b.0 as usize] = true;
        }
        BlockList { list, bits: Arc::new(bits) }
    }
    #[inline]
    pub fn contains(&self, b: Block) -> bool {
        self.bits.get(b.0 as usize).copied().unwrap_or(false)
    }
}

/// vanilla `BlockPredicate`.
#[derive(Clone, Debug)]
pub enum BlockPredicate {
    MatchingBlocks { offset: (i32, i32, i32), blocks: BlockList },
    MatchingBlockTag { offset: (i32, i32, i32), blocks: BlockList },
    MatchingFluids { offset: (i32, i32, i32), fluids: Vec<FluidMatch> },
    MatchingBiomes(Vec<u16>),
    HasSturdyFace { offset: (i32, i32, i32), direction: Dir },
    Solid { offset: (i32, i32, i32) },
    Replaceable { offset: (i32, i32, i32) },
    WouldSurvive { offset: (i32, i32, i32), state: BlockState },
    InsideWorldBounds { offset: (i32, i32, i32) },
    AnyOf(Vec<BlockPredicate>),
    AllOf(Vec<BlockPredicate>),
    Not(Box<BlockPredicate>),
    True,
    Unobstructed,
    HeightRange { min: Anchor, max: Anchor },
    VolumeMatch { min: (i32, i32, i32), max: (i32, i32, i32), pred: Box<BlockPredicate> },
}

/// A fluid in a `HolderSet<Fluid>` (`minecraft:empty`, `water`, `flowing_water`, `lava`, `flowing_lava`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FluidMatch {
    Empty,
    Water,
    FlowingWater,
    Lava,
    FlowingLava,
}

impl FluidMatch {
    fn matches(self, s: BlockState) -> bool {
        let f = s.fluid();
        match self {
            FluidMatch::Empty => f.is_empty(),
            FluidMatch::Water => f.kind == "minecraft:water",
            FluidMatch::FlowingWater => f.kind == "minecraft:flowing_water",
            FluidMatch::Lava => f.kind == "minecraft:lava",
            FluidMatch::FlowingLava => f.kind == "minecraft:flowing_lava",
        }
    }
}

pub(crate) fn vec3i(v: &Value, max: i32) -> PResult<(i32, i32, i32)> {
    let a = v.as_array().ok_or_else(|| DfError("Vec3i must be a list".into()))?;
    if a.len() != 3 {
        return err("Vec3i must have 3 elements");
    }
    let p = |i: usize| -> PResult<i32> { crate::density::parse::int_value(&a[i]) };
    let r = (p(0)?, p(1)?, p(2)?);
    if r.0.abs() > max || r.1.abs() > max || r.2.abs() > max {
        return err(format!("Position out of range, expected at most {max}"));
    }
    Ok(r)
}

fn offset(v: &Value) -> PResult<(i32, i32, i32)> {
    match v.get("offset") {
        Some(o) => vec3i(o, 16),
        None => Ok((0, 0, 0)),
    }
}

impl BlockPredicate {
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<BlockPredicate> {
        let t = type_name(v)?;
        Ok(match t.as_str() {
            "minecraft:matching_blocks" => BlockPredicate::MatchingBlocks { offset: offset(v)?, blocks: l.block_list(get(v, "blocks")?)? },
            "minecraft:matching_block_tag" => {
                let tag = get(v, "tag")?.as_str().ok_or_else(|| DfError("tag must be a string".into()))?;
                BlockPredicate::MatchingBlockTag { offset: offset(v)?, blocks: l.block_tag(tag)? }
            }
            "minecraft:matching_fluids" => BlockPredicate::MatchingFluids { offset: offset(v)?, fluids: l.fluid_list(get(v, "fluids")?)? },
            "minecraft:matching_biomes" => BlockPredicate::MatchingBiomes(l.biome_list(get(v, "biomes")?)?),
            "minecraft:has_sturdy_face" => {
                let d = get(v, "direction")?.as_str().and_then(Dir::from_name).ok_or_else(|| DfError("bad direction".into()))?;
                BlockPredicate::HasSturdyFace { offset: offset(v)?, direction: d }
            }
            "minecraft:solid" => BlockPredicate::Solid { offset: offset(v)? },
            "minecraft:replaceable" => BlockPredicate::Replaceable { offset: offset(v)? },
            "minecraft:would_survive" => BlockPredicate::WouldSurvive { offset: offset(v)?, state: l.block_state(get(v, "state")?)? },
            "minecraft:inside_world_bounds" => BlockPredicate::InsideWorldBounds { offset: offset(v)? },
            "minecraft:any_of" | "minecraft:all_of" => {
                let a = get(v, "predicates")?.as_array().ok_or_else(|| DfError("predicates must be a list".into()))?;
                let mut out = Vec::with_capacity(a.len());
                for p in a {
                    out.push(BlockPredicate::parse(l, p)?);
                }
                if t == "minecraft:any_of" { BlockPredicate::AnyOf(out) } else { BlockPredicate::AllOf(out) }
            }
            "minecraft:not" => BlockPredicate::Not(Box::new(BlockPredicate::parse(l, get(v, "predicate")?)?)),
            "minecraft:true" => BlockPredicate::True,
            "minecraft:unobstructed" => BlockPredicate::Unobstructed,
            "minecraft:height_range" => BlockPredicate::HeightRange {
                min: crate::material::parse_anchor(get(v, "min_inclusive")?)?,
                max: crate::material::parse_anchor(get(v, "max_inclusive")?)?,
            },
            "minecraft:volume_match" => {
                let (min, max) = (vec3i(get(v, "min")?, 16)?, vec3i(get(v, "max")?, 16)?);
                if min.0 > max.0 || min.1 > max.1 || min.2 > max.2 {
                    return err("min bound cannot be larger than max bound");
                }
                BlockPredicate::VolumeMatch { min, max, pred: Box::new(BlockPredicate::parse(l, get(v, "match")?)?) }
            }
            other => return err(format!("unknown block predicate type {other}")),
        })
    }

    /// vanilla `BlockPredicate.test(level, pos)`.
    pub fn test(&self, r: &WorldGenRegion, x: i32, y: i32, z: i32) -> bool {
        match self {
            BlockPredicate::MatchingBlocks { offset: o, blocks } => blocks.contains(r.block(x + o.0, y + o.1, z + o.2).block()),
            BlockPredicate::MatchingBlockTag { offset: o, blocks } => blocks.contains(r.block(x + o.0, y + o.1, z + o.2).block()),
            BlockPredicate::MatchingFluids { offset: o, fluids } => {
                let s = r.block(x + o.0, y + o.1, z + o.2);
                fluids.iter().any(|f| f.matches(s))
            }
            BlockPredicate::MatchingBiomes(list) => {
                let b = r.biome(x, y, z);
                list.contains(&b)
            }
            BlockPredicate::HasSturdyFace { offset: o, direction } => {
                blocks::is_face_sturdy(r.block(x + o.0, y + o.1, z + o.2), *direction, Support::Full)
            }
            BlockPredicate::Solid { offset: o } => blocks::is_solid(r.block(x + o.0, y + o.1, z + o.2)),
            BlockPredicate::Replaceable { offset: o } => blocks::can_be_replaced(r.block(x + o.0, y + o.1, z + o.2)),
            BlockPredicate::WouldSurvive { offset: o, state } => can_survive(r, *state, x + o.0, y + o.1, z + o.2),
            BlockPredicate::InsideWorldBounds { offset: o } => !r.is_outside_build_height(y + o.1),
            BlockPredicate::AnyOf(v) => v.iter().any(|p| p.test(r, x, y, z)),
            BlockPredicate::AllOf(v) => v.iter().all(|p| p.test(r, x, y, z)),
            BlockPredicate::Not(p) => !p.test(r, x, y, z),
            BlockPredicate::True => true,
            // No entities collide during generation (vanilla: entity collision check on the region).
            BlockPredicate::Unobstructed => true,
            BlockPredicate::HeightRange { min, max } => {
                let ctx = r.gen_context();
                y >= ctx.resolve(*min) && y <= ctx.resolve(*max)
            }
            BlockPredicate::VolumeMatch { min, max, pred } => {
                for ox in min.0..=max.0 {
                    for oz in min.2..=max.2 {
                        for oy in min.1..=max.1 {
                            if !pred.test(r, x + ox, y + oy, z + oz) {
                                return false;
                            }
                        }
                    }
                }
                true
            }
        }
    }
}

/// `BlockPredicate.ONLY_IN_AIR_PREDICATE` (`matchesTag(BlockTags.AIR)`).
pub fn only_in_air(r: &WorldGenRegion, s: BlockState) -> bool {
    r.tags().is(s, blocks::T::Air)
}

/// Fluid of a state is water (`FluidTags.WATER`).
pub fn is_water_fluid(s: BlockState) -> bool {
    blocks::fluid_kind(s) == FluidKind::Water
}
