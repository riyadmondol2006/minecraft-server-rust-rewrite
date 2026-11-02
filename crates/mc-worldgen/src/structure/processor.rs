//! vanilla: structure processors (`StructureProcessor` implementations, `RuleTest`,
//! `PosRuleTest`, `RuleBlockEntityModifier`), processor lists and
//! `StructureTemplate.processBlockInfos`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use mc_data::{Block, BlockState};
use mc_nbt::{Compound, Tag};
use serde_json::Value;

use super::Heightmap;
use super::block;
use super::data;
use super::geom::{Axis, BlockPos};
use super::level::StructureLevel;
use super::rand::{Rng, legacy};
use super::template::{BlockInfo, PlaceSettings, SettingsRng, transform};
use crate::density::DfError;
use crate::density::parse::{Loader, PResult, normalize_id};

/// A set of blocks (block holder set or tag) as a dense mask over block ids.
#[derive(Debug, Clone)]
pub struct BlockMask(Vec<bool>);

impl BlockMask {
    pub fn from_blocks(bl: &[Block]) -> BlockMask {
        let mut v = vec![false; Block::COUNT];
        for b in bl {
            v[b.0 as usize] = true;
        }
        BlockMask(v)
    }
    pub fn from_tag(loader: &Loader, tag: &str) -> PResult<BlockMask> {
        let names = crate::tags::resolve_tag(loader, "block", tag)?;
        let bl: Vec<Block> = names.iter().filter_map(|n| Block::from_name(n)).collect();
        Ok(Self::from_blocks(&bl))
    }
    #[inline]
    pub fn contains(&self, b: Block) -> bool {
        self.0.get(b.0 as usize).copied().unwrap_or(false)
    }
}

fn err<T>(m: impl Into<String>) -> PResult<T> {
    Err(DfError(m.into()))
}

/// vanilla: `BlockState.CODEC` in 26.3 (`id` + `properties`, or a bare id).
pub fn parse_state(v: &Value) -> PResult<BlockState> {
    match v {
        Value::String(s) => {
            Block::from_name(&normalize_id(s)).map(|b| b.default_state()).ok_or_else(|| DfError(format!("unknown block {s}")))
        }
        Value::Object(o) => {
            let id =
                o.get("id").or_else(|| o.get("Name")).and_then(|x| x.as_str()).ok_or_else(|| DfError("block state needs an id".into()))?;
            let b = Block::from_name(&normalize_id(id)).ok_or_else(|| DfError(format!("unknown block {id}")))?;
            let mut s = b.default_state();
            if let Some(Value::Object(p)) = o.get("properties").or_else(|| o.get("Properties")) {
                for (k, val) in p {
                    let vs = val.as_str().ok_or_else(|| DfError("property values must be strings".into()))?;
                    s = s.with(k, vs).ok_or_else(|| DfError(format!("invalid property {k}={vs} for {id}")))?;
                }
            }
            Ok(s)
        }
        _ => err("bad block state"),
    }
}

/// A block holder set (`#tag`, id or list of ids) as a lookup set.
fn parse_block_set(loader: &Loader, v: &Value) -> PResult<Arc<BlockMask>> {
    match v {
        Value::String(s) if s.starts_with('#') => Ok(Arc::new(BlockMask::from_tag(loader, &s[1..])?)),
        Value::String(s) => {
            Ok(Arc::new(BlockMask::from_blocks(
                &[Block::from_name(&normalize_id(s)).ok_or_else(|| DfError(format!("unknown block {s}")))?],
            )))
        }
        Value::Array(a) => {
            let mut bl = Vec::new();
            for e in a {
                let s = e.as_str().ok_or_else(|| DfError("block list entries must be ids".into()))?;
                bl.push(Block::from_name(&normalize_id(s)).ok_or_else(|| DfError(format!("unknown block {s}")))?);
            }
            Ok(Arc::new(BlockMask::from_blocks(&bl)))
        }
        _ => err("bad block holder set"),
    }
}

/// vanilla: `RuleTest`.
#[derive(Debug, Clone)]
pub enum RuleTest {
    AlwaysTrue,
    BlockMatch(Block),
    BlockStateMatch(BlockState),
    TagMatch(Arc<BlockMask>),
    RandomBlockMatch(Block, f32),
    RandomBlockStateMatch(BlockState, f32),
    AllOf(Vec<RuleTest>),
    AnyOf(Vec<RuleTest>),
    Not(Box<RuleTest>),
    HeightMatch(i32, i32),
}

impl RuleTest {
    pub fn parse(loader: &Loader, v: &Value) -> PResult<RuleTest> {
        let ty = normalize_id(data::get_str(v, "predicate_type")?);
        let blk = |k: &str| -> PResult<Block> {
            let s = data::get_str(v, k)?;
            Block::from_name(&normalize_id(s)).ok_or_else(|| DfError(format!("unknown block {s}")))
        };
        let list = |k: &str| -> PResult<Vec<RuleTest>> {
            data::get(v, k)?
                .as_array()
                .ok_or_else(|| DfError("rules must be a list".into()))?
                .iter()
                .map(|r| RuleTest::parse(loader, r))
                .collect()
        };
        Ok(match ty.as_str() {
            "minecraft:always_true" => RuleTest::AlwaysTrue,
            "minecraft:block_match" => RuleTest::BlockMatch(blk("block")?),
            "minecraft:blockstate_match" => RuleTest::BlockStateMatch(parse_state(data::get(v, "block_state")?)?),
            "minecraft:tag_match" => RuleTest::TagMatch(Arc::new(BlockMask::from_tag(loader, data::get_str(v, "tag")?)?)),
            "minecraft:random_block_match" => RuleTest::RandomBlockMatch(blk("block")?, data::get_f32(v, "probability")?),
            "minecraft:random_blockstate_match" => {
                RuleTest::RandomBlockStateMatch(parse_state(data::get(v, "block_state")?)?, data::get_f32(v, "probability")?)
            }
            "minecraft:all_of" => RuleTest::AllOf(list("rules")?),
            "minecraft:any_of" => RuleTest::AnyOf(list("rules")?),
            "minecraft:not" => RuleTest::Not(Box::new(RuleTest::parse(loader, data::get(v, "rule")?)?)),
            "minecraft:height_match" => RuleTest::HeightMatch(data::get_i32(v, "min_inclusive")?, data::get_i32(v, "max_inclusive")?),
            o => return err(format!("unknown rule test {o}")),
        })
    }
    /// vanilla: `RuleTest.test`.
    pub fn test(&self, s: BlockState, pos: BlockPos, r: &mut dyn Rng) -> bool {
        match self {
            RuleTest::AlwaysTrue => true,
            RuleTest::BlockMatch(b) => s.block() == *b,
            RuleTest::BlockStateMatch(t) => s == *t,
            RuleTest::TagMatch(t) => t.contains(s.block()),
            RuleTest::RandomBlockMatch(b, p) => s.block() == *b && r.next_float() < *p,
            RuleTest::RandomBlockStateMatch(t, p) => s == *t && r.next_float() < *p,
            RuleTest::AllOf(l) => l.iter().all(|t| t.test(s, pos, r)),
            RuleTest::AnyOf(l) => l.iter().any(|t| t.test(s, pos, r)),
            RuleTest::Not(t) => !t.test(s, pos, r),
            RuleTest::HeightMatch(a, b) => *a <= pos.y && pos.y <= *b,
        }
    }
    /// vanilla: `RuleTest.testAgainstWorldState` (only `AlwaysTrueTest` overrides it).
    pub fn test_world(&self, level: &mut dyn StructureLevel, pos: BlockPos, r: &mut dyn Rng) -> bool {
        match self {
            RuleTest::AlwaysTrue => true,
            _ => self.test(level.block_state(pos), pos, r),
        }
    }
}

/// vanilla: `PosRuleTest`.
#[derive(Debug, Clone)]
pub enum PosRuleTest {
    AlwaysTrue,
    Linear { min_chance: f32, max_chance: f32, min_dist: i32, max_dist: i32 },
    AxisAlignedLinear { min_chance: f32, max_chance: f32, min_dist: i32, max_dist: i32, axis: Axis },
}

fn clamped_lerp_f(f: f32, min: f32, max: f32) -> f32 {
    if f < 0.0 {
        min
    } else if f > 1.0 {
        max
    } else {
        min + f * (max - min)
    }
}

impl PosRuleTest {
    fn parse(v: &Value) -> PResult<PosRuleTest> {
        let ty = normalize_id(data::get_str(v, "predicate_type")?);
        let f = |k| data::opt_f32(v, k, 0.0);
        let i = |k| data::opt_i32(v, k, 0);
        Ok(match ty.as_str() {
            "minecraft:always_true" => PosRuleTest::AlwaysTrue,
            "minecraft:linear_pos" => {
                let (min_dist, max_dist) = (i("min_dist")?, i("max_dist")?);
                if min_dist >= max_dist {
                    return err(format!("Invalid range: [{min_dist},{max_dist}]"));
                }
                PosRuleTest::Linear { min_chance: f("min_chance")?, max_chance: f("max_chance")?, min_dist, max_dist }
            }
            "minecraft:axis_aligned_linear_pos" => {
                let (min_dist, max_dist) = (i("min_dist")?, i("max_dist")?);
                if min_dist >= max_dist {
                    return err(format!("Invalid range: [{min_dist},{max_dist}]"));
                }
                let axis = match v.get("axis").and_then(|x| x.as_str()).unwrap_or("y") {
                    "x" => Axis::X,
                    "z" => Axis::Z,
                    _ => Axis::Y,
                };
                PosRuleTest::AxisAlignedLinear { min_chance: f("min_chance")?, max_chance: f("max_chance")?, min_dist, max_dist, axis }
            }
            o => return err(format!("unknown position predicate {o}")),
        })
    }
    fn test(&self, _in_template: BlockPos, world: BlockPos, reference: BlockPos, r: &mut dyn Rng) -> bool {
        match *self {
            PosRuleTest::AlwaysTrue => true,
            PosRuleTest::Linear { min_chance, max_chance, min_dist, max_dist } => {
                let dist = (world.x - reference.x).abs() + (world.y - reference.y).abs() + (world.z - reference.z).abs();
                let rnd = r.next_float();
                rnd <= clamped_lerp_f((dist as f32 - min_dist as f32) / (max_dist as f32 - min_dist as f32), min_chance, max_chance)
            }
            PosRuleTest::AxisAlignedLinear { min_chance, max_chance, min_dist, max_dist, axis } => {
                let (sx, sy, sz) = match axis {
                    Axis::X => (1, 0, 0),
                    Axis::Y => (0, 1, 0),
                    Axis::Z => (0, 0, 1),
                };
                let xd = ((world.x - reference.x) * sx).abs() as f32;
                let yd = ((world.y - reference.y) * sy).abs() as f32;
                let zd = ((world.z - reference.z) * sz).abs() as f32;
                let dist = (xd + yd + zd) as i32;
                let rnd = r.next_float();
                rnd <= clamped_lerp_f((dist as f32 - min_dist as f32) / (max_dist as f32 - min_dist as f32), min_chance, max_chance)
            }
        }
    }
}

/// vanilla: `RuleBlockEntityModifier`.
#[derive(Debug, Clone)]
pub enum BeModifier {
    Passthrough,
    Clear,
    AppendStatic(Compound),
    AppendLoot(String),
}

impl BeModifier {
    fn parse(v: &Value) -> PResult<BeModifier> {
        let ty = normalize_id(data::get_str(v, "type")?);
        Ok(match ty.as_str() {
            "minecraft:passthrough" => BeModifier::Passthrough,
            "minecraft:clear" => BeModifier::Clear,
            "minecraft:append_static" => match super::nbt::json_to_nbt(data::get(v, "data")?) {
                Tag::Compound(c) => BeModifier::AppendStatic(c),
                _ => return err("append_static data must be a compound"),
            },
            "minecraft:append_loot" => BeModifier::AppendLoot(normalize_id(data::get_str(v, "loot_table")?)),
            o => return err(format!("unknown block entity modifier {o}")),
        })
    }
    fn apply(&self, r: &mut dyn Rng, existing: Option<Compound>) -> Option<Compound> {
        match self {
            BeModifier::Passthrough => existing,
            BeModifier::Clear => Some(Compound::new()),
            BeModifier::AppendStatic(tag) => match existing {
                None => Some(tag.clone()),
                Some(mut e) => {
                    merge(&mut e, tag);
                    Some(e)
                }
            },
            BeModifier::AppendLoot(t) => {
                let mut e = existing.unwrap_or_default();
                e.insert("LootTable".into(), Tag::String(t.clone()));
                e.insert("LootTableSeed".into(), Tag::Long(r.next_long()));
                Some(e)
            }
        }
    }
}

/// vanilla: `CompoundTag.merge`.
pub fn merge(dst: &mut Compound, src: &Compound) {
    for (k, v) in src {
        match (dst.get_mut(k), v) {
            (Some(Tag::Compound(d)), Tag::Compound(s)) => merge(d, s),
            _ => {
                dst.insert(k.clone(), v.clone());
            }
        }
    }
}

/// vanilla: `ProcessorRule`.
#[derive(Debug, Clone)]
pub struct ProcessorRule {
    pub input: RuleTest,
    pub location: RuleTest,
    pub position: PosRuleTest,
    pub output: BlockState,
    pub modifier: BeModifier,
}

/// vanilla: `IntProvider` subset accepted by `CappedProcessor.limit`.
#[derive(Debug, Clone)]
pub enum IntProvider {
    Constant(i32),
    Uniform(i32, i32),
}

impl IntProvider {
    fn parse(v: &Value) -> PResult<IntProvider> {
        if let Some(i) = data::as_i32(v) {
            return Ok(IntProvider::Constant(i));
        }
        let ty = normalize_id(data::get_str(v, "type")?);
        Ok(match ty.as_str() {
            "minecraft:constant" => IntProvider::Constant(data::get_i32(v, "value")?),
            "minecraft:uniform" => IntProvider::Uniform(data::get_i32(v, "min_inclusive")?, data::get_i32(v, "max_inclusive")?),
            o => return err(format!("unimplemented: int provider {o} in capped processor")),
        })
    }
    fn max_inclusive(&self) -> i32 {
        match *self {
            IntProvider::Constant(c) => c,
            IntProvider::Uniform(_, b) => b,
        }
    }
    fn sample(&self, r: &mut dyn Rng) -> i32 {
        match *self {
            IntProvider::Constant(c) => c,
            IntProvider::Uniform(a, b) => super::rand::random_between_inclusive(r, a, b),
        }
    }
}

/// vanilla: `StructureProcessor` implementations.
#[derive(Debug, Clone)]
pub enum Processor {
    BlockIgnore(Vec<Block>),
    BlockRot { rottable: Option<Arc<BlockMask>>, integrity: f32 },
    Gravity { heightmap: Heightmap, offset: i32 },
    Rule(Vec<ProcessorRule>),
    Nop,
    BlockAge { mossiness: f32 },
    BlackstoneReplace,
    JigsawReplacement,
    ProtectedBlocks(Arc<BlockMask>),
    LavaSubmergedBlock,
    Capped { delegate: Box<Processor>, limit: IntProvider },
}

impl Processor {
    pub fn parse(loader: &Loader, v: &Value) -> PResult<Processor> {
        let ty = normalize_id(data::get_str(v, "processor_type")?);
        Ok(match ty.as_str() {
            "minecraft:block_ignore" => {
                let mut bl = Vec::new();
                for b in data::get(v, "blocks")?.as_array().ok_or_else(|| DfError("blocks must be a list".into()))? {
                    bl.push(parse_state(b)?.block());
                }
                Processor::BlockIgnore(bl)
            }
            "minecraft:block_rot" => Processor::BlockRot {
                rottable: match v.get("rottable_blocks") {
                    None => None,
                    Some(x) => Some(parse_block_set(loader, x)?),
                },
                integrity: data::get_f32(v, "integrity")?,
            },
            "minecraft:gravity" => Processor::Gravity {
                heightmap: match v.get("heightmap") {
                    None => Heightmap::WorldSurfaceWg,
                    Some(h) => Heightmap::parse(h.as_str().unwrap_or(""))?,
                },
                offset: data::opt_i32(v, "offset", 0)?,
            },
            "minecraft:rule" => {
                let mut rules = Vec::new();
                for r in data::get(v, "rules")?.as_array().ok_or_else(|| DfError("rules must be a list".into()))? {
                    rules.push(ProcessorRule {
                        input: RuleTest::parse(loader, data::get(r, "input_predicate")?)?,
                        location: RuleTest::parse(loader, data::get(r, "location_predicate")?)?,
                        position: match r.get("position_predicate") {
                            None => PosRuleTest::AlwaysTrue,
                            Some(p) => PosRuleTest::parse(p).unwrap_or(PosRuleTest::AlwaysTrue),
                        },
                        output: parse_state(data::get(r, "output_state")?)?,
                        modifier: match r.get("block_entity_modifier") {
                            None => BeModifier::Passthrough,
                            Some(m) => BeModifier::parse(m).unwrap_or(BeModifier::Passthrough),
                        },
                    });
                }
                Processor::Rule(rules)
            }
            "minecraft:nop" => Processor::Nop,
            "minecraft:block_age" => Processor::BlockAge { mossiness: data::get_f32(v, "mossiness")? },
            "minecraft:blackstone_replace" => Processor::BlackstoneReplace,
            "minecraft:jigsaw_replacement" => Processor::JigsawReplacement,
            "minecraft:protected_blocks" => Processor::ProtectedBlocks(parse_block_set(loader, data::get(v, "value")?)?),
            "minecraft:lava_submerged_block" => Processor::LavaSubmergedBlock,
            "minecraft:capped" => Processor::Capped {
                delegate: Box::new(Processor::parse(loader, data::get(v, "delegate")?)?),
                limit: IntProvider::parse(data::get(v, "limit")?)?,
            },
            o => return err(format!("unknown structure processor {o}")),
        })
    }

    /// vanilla: `evaluatesEntirePieceState`.
    pub fn evaluates_entire_piece(&self) -> bool {
        matches!(self, Processor::Capped { .. })
    }

    /// vanilla: `StructureProcessor.processBlock` (`rng` = `settings.getRandom(pos)`).
    #[allow(clippy::too_many_arguments)]
    pub fn process_block(
        &self,
        level: &mut dyn StructureLevel,
        _target: BlockPos,
        reference: BlockPos,
        template_relative: BlockPos,
        info: BlockInfo,
        settings: &PlaceSettings,
        rng: &mut SettingsRng<'_>,
    ) -> Option<BlockInfo> {
        match self {
            Processor::BlockIgnore(bl) => {
                if bl.contains(&info.state.block()) {
                    None
                } else {
                    Some(info)
                }
            }
            Processor::BlockRot { rottable, integrity } => {
                // `nextFloat` is short-circuited by the rottable test (matters for explicit randoms)
                if rottable.as_ref().is_some_and(|t| !t.contains(info.state.block()))
                    || rng.with(info.pos, |r| r.next_float()) <= *integrity
                {
                    Some(info)
                } else {
                    None
                }
            }
            Processor::Gravity { heightmap, offset } => {
                let height = level.height_at(*heightmap, info.pos.x, info.pos.z) + offset;
                Some(BlockInfo {
                    pos: BlockPos::new(info.pos.x, height + template_relative.y, info.pos.z),
                    state: info.state,
                    nbt: info.nbt,
                })
            }
            Processor::Rule(rules) => {
                let mut r = legacy(crate::mth::get_seed(info.pos.x, info.pos.y, info.pos.z));
                for rule in rules {
                    if rule.input.test(info.state, info.pos, &mut r)
                        && rule.location.test_world(level, info.pos, &mut r)
                        && rule.position.test(template_relative, info.pos, reference, &mut r)
                    {
                        let nbt = rule.modifier.apply(&mut r, info.nbt.clone());
                        return Some(BlockInfo { pos: info.pos, state: rule.output, nbt });
                    }
                }
                Some(info)
            }
            Processor::Nop => Some(info),
            Processor::BlockAge { mossiness } => block_age(info, *mossiness, settings, rng),
            Processor::BlackstoneReplace => blackstone_replace(info),
            Processor::JigsawReplacement => {
                if !block::is(info.state, "minecraft:jigsaw") {
                    return Some(info);
                }
                let Some(nbt) = &info.nbt else { return Some(info) };
                let s = nbt.get("final_state").and_then(|t| t.as_str()).unwrap_or("minecraft:air");
                match parse_state_string(s) {
                    Some(st) if block::is(st, "minecraft:structure_void") => None,
                    Some(st) => Some(BlockInfo { pos: info.pos, state: st, nbt: None }),
                    None => None,
                }
            }
            Processor::ProtectedBlocks(set) => {
                if set.contains(level.block_state(info.pos).block()) {
                    None
                } else {
                    Some(info)
                }
            }
            Processor::LavaSubmergedBlock => {
                let was_lava = block::is(level.block_state(info.pos), "minecraft:lava");
                if was_lava && !block::outline_full(info.state) {
                    Some(BlockInfo { pos: info.pos, state: block::default_state("minecraft:lava"), nbt: info.nbt })
                } else {
                    Some(info)
                }
            }
            Processor::Capped { .. } => Some(info),
        }
    }
}

/// `BlockStateParser.parseForBlock` for `final_state` strings (state syntax; NBT ignored).
pub fn parse_state_string(s: &str) -> Option<BlockState> {
    let s = s.trim();
    let end = s.find('{').unwrap_or(s.len());
    BlockState::parse(&s[..end])
}

fn random_facing_stairs(r: &mut dyn Rng, stairs: &str) -> BlockState {
    let d = super::geom::Direction::random_horizontal(r);
    let half = if r.next_int_bound(2) == 0 { "top" } else { "bottom" };
    block::with(block::with_dir(block::default_state(stairs), "facing", d), "half", half)
}

/// vanilla: `BlockAgeProcessor.processBlock`.
fn block_age(info: BlockInfo, mossiness: f32, _settings: &PlaceSettings, rng: &mut SettingsRng<'_>) -> Option<BlockInfo> {
    let pos = info.pos;
    rng.with(pos, |r| block_age_with(info, mossiness, r))
}

fn block_age_with(info: BlockInfo, mossiness: f32, r: &mut dyn Rng) -> Option<BlockInfo> {
    let s = info.state;
    let pick = |r: &mut dyn Rng, mossy: &[BlockState], non: &[BlockState]| -> BlockState {
        if r.next_float() < mossiness {
            mossy[r.next_int_bound(mossy.len() as i32) as usize]
        } else {
            non[r.next_int_bound(non.len() as i32) as usize]
        }
    };
    let name = s.block().name();
    let new = if matches!(name, "minecraft:stone_bricks" | "minecraft:stone" | "minecraft:chiseled_stone_bricks") {
        if r.next_float() >= 0.5 {
            None
        } else {
            let non =
                [block::default_state("minecraft:cracked_stone_bricks"), random_facing_stairs(&mut *r, "minecraft:stone_brick_stairs")];
            let mossy =
                [block::default_state("minecraft:mossy_stone_bricks"), random_facing_stairs(&mut *r, "minecraft:mossy_stone_brick_stairs")];
            Some(pick(&mut *r, &mossy, &non))
        }
    } else if tag_contains("minecraft:stairs", s) {
        if r.next_float() >= 0.5 {
            None
        } else {
            let mossy = [
                block::with_properties_of(block::block("minecraft:mossy_stone_brick_stairs"), s),
                block::default_state("minecraft:mossy_stone_brick_slab"),
            ];
            let non = [block::default_state("minecraft:stone_slab"), block::default_state("minecraft:stone_brick_slab")];
            Some(pick(&mut *r, &mossy, &non))
        }
    } else if tag_contains("minecraft:slabs", s) {
        if r.next_float() < mossiness { Some(block::with_properties_of(block::block("minecraft:mossy_stone_brick_slab"), s)) } else { None }
    } else if tag_contains("minecraft:walls", s) {
        if r.next_float() < mossiness { Some(block::with_properties_of(block::block("minecraft:mossy_stone_brick_wall"), s)) } else { None }
    } else if name == "minecraft:obsidian" {
        if r.next_float() < 0.15 { Some(block::default_state("minecraft:crying_obsidian")) } else { None }
    } else {
        None
    };
    match new {
        Some(n) => Some(BlockInfo { pos: info.pos, state: n, nbt: info.nbt }),
        None => Some(info),
    }
}

/// Block tags used by hard-coded structure code (`#stairs`, `#slabs`, `#walls`, `#ice`,
/// `#features_cannot_replace`), registered from the data pack by [`register_builtin_tags`] when
/// the structure registry loads.
pub fn tag_contains(tag: &str, s: BlockState) -> bool {
    BUILTIN.get().and_then(|m| m.get(tag)).is_some_and(|t| t.contains(s.block()))
}

pub fn register_builtin_tags(loader: &Loader) -> PResult<()> {
    if BUILTIN.get().is_some() {
        return Ok(());
    }
    let mut m = HashMap::new();
    for t in [
        "minecraft:stairs",
        "minecraft:slabs",
        "minecraft:walls",
        "minecraft:ice",
        "minecraft:features_cannot_replace",
        "minecraft:fences",
        "minecraft:wooden_fences",
        "minecraft:shulker_boxes",
        "minecraft:wall_post_override",
    ] {
        m.insert(t.to_string(), Arc::new(BlockMask::from_tag(loader, t)?));
    }
    let _ = BUILTIN.set(m);
    Ok(())
}

static BUILTIN: std::sync::OnceLock<HashMap<String, Arc<BlockMask>>> = std::sync::OnceLock::new();

/// vanilla: `BlackstoneReplaceProcessor`.
fn blackstone_replace(info: BlockInfo) -> Option<BlockInfo> {
    let to = match info.state.block().name() {
        "minecraft:cobblestone" | "minecraft:mossy_cobblestone" => "minecraft:blackstone",
        "minecraft:stone" => "minecraft:polished_blackstone",
        "minecraft:stone_bricks" | "minecraft:mossy_stone_bricks" => "minecraft:polished_blackstone_bricks",
        "minecraft:cobblestone_stairs" | "minecraft:mossy_cobblestone_stairs" => "minecraft:blackstone_stairs",
        "minecraft:stone_stairs" => "minecraft:polished_blackstone_stairs",
        "minecraft:stone_brick_stairs" | "minecraft:mossy_stone_brick_stairs" => "minecraft:polished_blackstone_brick_stairs",
        "minecraft:cobblestone_slab" | "minecraft:mossy_cobblestone_slab" => "minecraft:blackstone_slab",
        "minecraft:smooth_stone_slab" | "minecraft:stone_slab" => "minecraft:polished_blackstone_slab",
        "minecraft:stone_brick_slab" | "minecraft:mossy_stone_brick_slab" => "minecraft:polished_blackstone_brick_slab",
        "minecraft:stone_brick_wall" | "minecraft:mossy_stone_brick_wall" => "minecraft:polished_blackstone_brick_wall",
        "minecraft:cobblestone_wall" | "minecraft:mossy_cobblestone_wall" => "minecraft:blackstone_wall",
        "minecraft:chiseled_stone_bricks" => "minecraft:chiseled_polished_blackstone",
        "minecraft:cracked_stone_bricks" => "minecraft:cracked_polished_blackstone_bricks",
        "minecraft:iron_bars" => "minecraft:iron_chain",
        _ => return Some(info),
    };
    let old = info.state;
    let mut s = block::default_state(to);
    for p in ["facing", "half", "type"] {
        if let Some(v) = old.get(p)
            && s.get(p).is_some()
        {
            s = block::with(s, p, v);
        }
    }
    Some(BlockInfo { pos: info.pos, state: s, nbt: info.nbt })
}

/// vanilla: `StructureTemplate.processBlockInfos`.
pub fn process_block_infos(
    level: &mut dyn StructureLevel,
    position: BlockPos,
    reference: BlockPos,
    settings: &PlaceSettings,
    infos: &[BlockInfo],
    rng: &mut SettingsRng<'_>,
) -> Vec<BlockInfo> {
    let only_current_chunk = !settings.processors.iter().any(|p| p.evaluates_entire_piece());
    let mut original = Vec::new();
    let mut processed = Vec::new();
    for info in infos {
        let pos = transform(info.pos, settings.mirror, settings.rotation, settings.pivot).add(position);
        if only_current_chunk && settings.bounding_box.is_some_and(|bb| !bb.is_inside_pos(pos)) {
            continue;
        }
        let mut cur = Some(BlockInfo { pos, state: info.state, nbt: info.nbt.clone() });
        for p in &settings.processors {
            let Some(c) = cur else { break };
            cur = p.process_block(level, position, reference, info.pos, c, settings, rng);
        }
        if let Some(c) = cur {
            processed.push(c);
            original.push(info.clone());
        }
    }
    for p in &settings.processors {
        if let Processor::Capped { delegate, limit } = &**p {
            capped_finalize(level, position, reference, &original, &mut processed, settings, delegate, limit, rng);
        }
    }
    processed
}

/// vanilla: `CappedProcessor.finalizeProcessing`.
#[allow(clippy::too_many_arguments)]
fn capped_finalize(
    level: &mut dyn StructureLevel,
    position: BlockPos,
    reference: BlockPos,
    original: &[BlockInfo],
    processed: &mut [BlockInfo],
    settings: &PlaceSettings,
    delegate: &Processor,
    limit: &IntProvider,
    rng: &mut SettingsRng<'_>,
) {
    if limit.max_inclusive() == 0 || processed.is_empty() || original.len() != processed.len() {
        return;
    }
    let mut r = legacy(level.seed()).fork_positional().at(position.x, position.y, position.z);
    let max = limit.sample(&mut r).min(processed.len() as i32);
    if max < 1 {
        return;
    }
    let mut idx: Vec<usize> = (0..processed.len()).collect();
    super::rand::shuffle(&mut idx, &mut r);
    let mut replaced = 0;
    for i in idx {
        if replaced >= max {
            break;
        }
        let cur = processed[i].clone();
        if let Some(alt) = delegate.process_block(level, position, reference, original[i].pos, cur.clone(), settings, rng)
            && alt != cur
        {
            replaced += 1;
            processed[i] = alt;
        }
    }
}

/// Lazily loaded `worldgen/processor_list` registry plus inline lists.
#[derive(Default)]
pub struct ProcessorRegistry {
    pub cache: Mutex<HashMap<String, Arc<Vec<Arc<Processor>>>>>,
}

impl ProcessorRegistry {
    pub fn new() -> Self {
        Self::default()
    }
    /// vanilla: `StructureProcessorType.LIST_CODEC` (registry id, or `{"processors": [...]}`,
    /// or a bare list).
    pub fn resolve(&self, loader: &Loader, v: &Value) -> PResult<Arc<Vec<Arc<Processor>>>> {
        let parse_list = |v: &Value| -> PResult<Vec<Arc<Processor>>> {
            let list = match v {
                Value::Object(o) => o.get("processors").ok_or_else(|| DfError("missing processors".into()))?,
                other => other,
            };
            let arr = list.as_array().ok_or_else(|| DfError("processors must be a list".into()))?;
            arr.iter().map(|p| Processor::parse(loader, p).map(Arc::new)).collect()
        };
        match v {
            Value::String(id) => {
                let id = normalize_id(id);
                if let Some(l) = self.cache.lock().unwrap_or_else(|e| e.into_inner()).get(&id) {
                    return Ok(l.clone());
                }
                let json = loader.read_json("worldgen/processor_list", &id)?;
                let l = Arc::new(parse_list(&json)?);
                self.cache.lock().unwrap_or_else(|e| e.into_inner()).insert(id, l.clone());
                Ok(l)
            }
            other => Ok(Arc::new(parse_list(other)?)),
        }
    }
}
