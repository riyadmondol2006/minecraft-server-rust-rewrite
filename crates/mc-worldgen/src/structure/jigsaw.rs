//! vanilla: `JigsawStructure`, `JigsawPlacement`, `StructureTemplatePool`, pool elements,
//! pool aliases and `PoolElementStructurePiece`.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::Value;

use super::data::{self, HeightProvider, TerrainAdjustment};
use super::geom::{BlockPos, BoundingBox, Direction, Rotation};
use super::piece::{Frame, PieceData, PieceType, StructurePiece};
use super::rand::{Rng, shuffle};
use super::template::{JigsawInfo, JointType, LiquidSettings, PlaceSettings, TemplateManager};
use super::{GenCtx, GenerationStub, Heightmap, StructureRegistry, StubPieces};
use crate::density::DfError;
use crate::density::parse::{Loader, PResult, normalize_id};

/// vanilla: `StructureTemplatePool.Projection`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Projection {
    TerrainMatching,
    Rigid,
}

impl Projection {
    pub fn parse(s: &str) -> PResult<Projection> {
        match s {
            "terrain_matching" => Ok(Projection::TerrainMatching),
            "rigid" => Ok(Projection::Rigid),
            o => Err(DfError(format!("unknown projection {o}"))),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Projection::TerrainMatching => "terrain_matching",
            Projection::Rigid => "rigid",
        }
    }
}

/// vanilla: `StructurePoolElement` subclasses.
#[derive(Debug)]
pub enum PoolElement {
    Empty,
    Single {
        legacy: bool,
        template: String,
        /// `processors` as written (registry id or inline list), resolved at placement.
        processors: Value,
        projection: Projection,
        override_liquid: Option<LiquidSettings>,
    },
    List {
        elements: Vec<Arc<PoolElement>>,
        projection: Projection,
    },
    Feature {
        feature: Value,
        projection: Projection,
    },
}

impl PoolElement {
    pub(crate) fn parse(v: &Value, forced_projection: Option<Projection>) -> PResult<PoolElement> {
        let ty = normalize_id(data::get_str(v, "element_type")?);
        if ty == "minecraft:empty_pool_element" {
            return Ok(PoolElement::Empty);
        }
        let projection = match forced_projection {
            Some(p) => p,
            None => Projection::parse(data::get_str(v, "projection")?)?,
        };
        Ok(match ty.as_str() {
            "minecraft:single_pool_element" | "minecraft:legacy_single_pool_element" => PoolElement::Single {
                legacy: ty == "minecraft:legacy_single_pool_element",
                template: normalize_id(data::get_str(v, "location")?),
                processors: data::get(v, "processors")?.clone(),
                projection,
                override_liquid: match v.get("override_liquid_settings") {
                    None => None,
                    Some(s) => {
                        Some(s.as_str().and_then(LiquidSettings::parse).ok_or_else(|| DfError("bad override_liquid_settings".into()))?)
                    }
                },
            },
            "minecraft:list_pool_element" => {
                // vanilla: `ListPoolElement` forces its projection onto every element.
                let list = data::get(v, "elements")?.as_array().ok_or_else(|| DfError("elements must be a list".into()))?;
                if list.is_empty() {
                    return Err(DfError("Elements are empty".into()));
                }
                let mut elements = Vec::new();
                for e in list {
                    elements.push(Arc::new(PoolElement::parse(e, Some(projection))?));
                }
                PoolElement::List { elements, projection }
            }
            "minecraft:feature_pool_element" => PoolElement::Feature { feature: data::get(v, "feature")?.clone(), projection },
            o => return Err(DfError(format!("unknown pool element type {o}"))),
        })
    }

    pub fn projection(&self) -> Projection {
        match self {
            PoolElement::Empty => Projection::TerrainMatching,
            PoolElement::Single { projection, .. } | PoolElement::List { projection, .. } | PoolElement::Feature { projection, .. } => {
                *projection
            }
        }
    }
    pub fn is_empty(&self) -> bool {
        matches!(self, PoolElement::Empty)
    }
    /// vanilla: `getGroundLevelDelta` (1 for every element type).
    pub fn ground_level_delta(&self) -> i32 {
        1
    }

    /// vanilla: `getShuffledJigsawBlocks`.
    pub fn shuffled_jigsaws(&self, tm: &TemplateManager, position: BlockPos, rotation: Rotation, random: &mut dyn Rng) -> Vec<JigsawInfo> {
        match self {
            PoolElement::Empty => Vec::new(),
            PoolElement::Single { template, .. } => {
                let mut j = tm.get(template).jigsaws(position, rotation);
                shuffle(&mut j, random);
                // stable sort, highest selection priority first
                j.sort_by_key(|a| std::cmp::Reverse(a.selection_priority));
                j
            }
            PoolElement::List { elements, .. } => elements[0].shuffled_jigsaws(tm, position, rotation, random),
            PoolElement::Feature { .. } => vec![JigsawInfo {
                pos: position,
                state: super::block::state("minecraft:jigsaw[orientation=down_south]"),
                joint: JointType::Rollable,
                name: None,
                pool: "minecraft:empty".into(),
                target: "minecraft:empty".into(),
                placement_priority: 0,
                selection_priority: 0,
            }],
        }
    }

    /// vanilla: `getBoundingBox` (never called for the empty element).
    pub fn bounding_box(&self, tm: &TemplateManager, position: BlockPos, rotation: Rotation) -> BoundingBox {
        match self {
            PoolElement::Empty => BoundingBox::at(position),
            PoolElement::Single { template, .. } => {
                let s = PlaceSettings { rotation, ..PlaceSettings::default() };
                tm.get(template).bounding_box(&s, position)
            }
            PoolElement::List { elements, .. } => {
                let boxes: Vec<BoundingBox> =
                    elements.iter().filter(|e| !e.is_empty()).map(|e| e.bounding_box(tm, position, rotation)).collect();
                BoundingBox::encapsulating_boxes(boxes.iter()).unwrap_or(BoundingBox::at(position))
            }
            PoolElement::Feature { .. } => BoundingBox::new(position.x, position.y, position.z, position.x, position.y, position.z),
        }
    }

    /// The element as written in the pool JSON (for `pool_element` NBT).
    pub fn element_type(&self) -> &'static str {
        match self {
            PoolElement::Empty => "minecraft:empty_pool_element",
            PoolElement::Single { legacy: true, .. } => "minecraft:legacy_single_pool_element",
            PoolElement::Single { .. } => "minecraft:single_pool_element",
            PoolElement::List { .. } => "minecraft:list_pool_element",
            PoolElement::Feature { .. } => "minecraft:feature_pool_element",
        }
    }
}

/// vanilla: `StructureTemplatePool`.
#[derive(Debug)]
pub struct Pool {
    pub name: String,
    pub fallback: String,
    /// Elements expanded by weight (vanilla `templates`).
    pub templates: Vec<Arc<PoolElement>>,
    max_size: OnceLock<i32>,
}

impl Pool {
    pub fn size(&self) -> usize {
        self.templates.len()
    }
    /// vanilla: `getMaxSize`.
    pub fn max_size(&self, tm: &TemplateManager) -> i32 {
        *self.max_size.get_or_init(|| {
            self.templates
                .iter()
                .filter(|t| !t.is_empty())
                .map(|t| t.bounding_box(tm, BlockPos::ZERO, Rotation::None).y_span())
                .max()
                .unwrap_or(0)
        })
    }
    /// vanilla: `getRandomTemplate`.
    pub fn random_template(&self, random: &mut dyn Rng) -> Arc<PoolElement> {
        if self.templates.is_empty() {
            return Arc::new(PoolElement::Empty);
        }
        self.templates[random.next_int_bound(self.templates.len() as i32) as usize].clone()
    }
    /// vanilla: `getShuffledTemplates` (`Util.shuffledCopy`).
    pub fn shuffled_templates(&self, random: &mut dyn Rng) -> Vec<Arc<PoolElement>> {
        let mut v = self.templates.clone();
        shuffle(&mut v, random);
        v
    }
}

/// Lazily loaded `worldgen/template_pool` registry.
#[derive(Default)]
pub struct PoolRegistry {
    cache: Mutex<HashMap<String, Option<Arc<Pool>>>>,
}

impl PoolRegistry {
    pub fn new() -> Self {
        Self::default()
    }
    /// `Registry.get(key)`; `None` if the pool does not exist or fails to parse.
    pub fn get(&self, loader: &Loader, name: &str) -> Option<Arc<Pool>> {
        let id = normalize_id(name);
        if let Some(p) = self.cache.lock().unwrap_or_else(|e| e.into_inner()).get(&id) {
            return p.clone();
        }
        let parsed = loader.read_json("worldgen/template_pool", &id).and_then(|v| Self::parse(&id, &v));
        let p = match parsed {
            Ok(p) => Some(Arc::new(p)),
            Err(e) => {
                if loader
                    .source()
                    .read(&format!(
                        "data/{}/worldgen/template_pool/{}.json",
                        id.split(':').next().unwrap_or("minecraft"),
                        id.split(':').nth(1).unwrap_or(&id)
                    ))
                    .is_some()
                {
                    eprintln!("mc-worldgen: bad template pool {id}: {}", e.0);
                }
                None
            }
        };
        self.cache.lock().unwrap_or_else(|e| e.into_inner()).insert(id, p.clone());
        p
    }
    fn parse(name: &str, v: &Value) -> PResult<Pool> {
        let fallback = normalize_id(data::get_str(v, "fallback")?);
        let list = data::get(v, "elements")?.as_array().ok_or_else(|| DfError("elements must be a list".into()))?;
        let mut templates = Vec::new();
        for e in list {
            let el = Arc::new(PoolElement::parse(data::get(e, "element")?, None)?);
            let w = data::get_i32(e, "weight")?;
            if !(1..=150).contains(&w) {
                return Err(DfError(format!("pool weight {w} outside [1, 150]")));
            }
            for _ in 0..w {
                templates.push(el.clone());
            }
        }
        Ok(Pool { name: name.to_string(), fallback, templates, max_size: OnceLock::new() })
    }
}

/// vanilla: `PoolAliasBinding`.
#[derive(Clone, Debug)]
pub enum PoolAlias {
    Direct { alias: String, target: String },
    Random { alias: String, targets: Vec<(String, i32)> },
    RandomGroup { groups: Vec<(Vec<PoolAlias>, i32)> },
}

fn weighted_pick<'a, T>(list: &'a [(T, i32)], random: &mut dyn Rng) -> &'a T {
    let total: i32 = list.iter().map(|(_, w)| *w).sum();
    let mut sel = random.next_int_bound(total);
    for (v, w) in list {
        sel -= w;
        if sel < 0 {
            return v;
        }
    }
    &list[list.len() - 1].0
}

impl PoolAlias {
    fn parse(v: &Value) -> PResult<PoolAlias> {
        let ty = normalize_id(data::get_str(v, "type")?);
        Ok(match ty.as_str() {
            "minecraft:direct" => {
                PoolAlias::Direct { alias: normalize_id(data::get_str(v, "alias")?), target: normalize_id(data::get_str(v, "target")?) }
            }
            "minecraft:random" => {
                let mut targets = Vec::new();
                for t in data::get(v, "targets")?.as_array().ok_or_else(|| DfError("targets must be a list".into()))? {
                    targets.push((normalize_id(data::get_str(t, "data")?), data::get_i32(t, "weight")?));
                }
                if targets.iter().map(|(_, w)| *w).sum::<i32>() <= 0 {
                    return Err(DfError("Weighted list must contain at least one entry with non-zero weight".into()));
                }
                PoolAlias::Random { alias: normalize_id(data::get_str(v, "alias")?), targets }
            }
            "minecraft:random_group" => {
                let mut groups = Vec::new();
                for g in data::get(v, "groups")?.as_array().ok_or_else(|| DfError("groups must be a list".into()))? {
                    let mut list = Vec::new();
                    for b in data::get(g, "data")?.as_array().ok_or_else(|| DfError("group data must be a list".into()))? {
                        list.push(PoolAlias::parse(b)?);
                    }
                    groups.push((list, data::get_i32(g, "weight")?));
                }
                if groups.iter().map(|(_, w)| *w).sum::<i32>() <= 0 {
                    return Err(DfError("Weighted list must contain at least one entry with non-zero weight".into()));
                }
                PoolAlias::RandomGroup { groups }
            }
            o => return Err(DfError(format!("unknown pool alias binding {o}"))),
        })
    }
    /// vanilla: `forEachResolved`.
    fn resolve(&self, random: &mut dyn Rng, out: &mut Vec<(String, String)>) {
        match self {
            PoolAlias::Direct { alias, target } => out.push((alias.clone(), target.clone())),
            PoolAlias::Random { alias, targets } => {
                let t = weighted_pick(targets, random).clone();
                out.push((alias.clone(), t));
            }
            PoolAlias::RandomGroup { groups } => {
                let list = weighted_pick(groups, random).clone();
                for b in &list {
                    b.resolve(random, out);
                }
            }
        }
    }
}

/// vanilla: `PoolAliasLookup.create`.
fn alias_lookup(bindings: &[PoolAlias], pos: BlockPos, seed: i64) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if bindings.is_empty() {
        return map;
    }
    let mut random = super::rand::legacy(seed).fork_positional().at(pos.x, pos.y, pos.z);
    let mut pairs = Vec::new();
    for b in bindings {
        b.resolve(&mut random, &mut pairs);
    }
    for (a, t) in pairs {
        map.insert(a, t);
    }
    map
}

fn lookup<'a>(map: &'a HashMap<String, String>, key: &'a str) -> &'a str {
    map.get(key).map(|s| s.as_str()).unwrap_or(key)
}

/// vanilla: `JigsawStructure.MaxDistance`.
#[derive(Clone, Copy, Debug)]
pub struct MaxDistance {
    pub horizontal: i32,
    pub vertical: i32,
}

/// vanilla: `DimensionPadding`; `explicit` mirrors the identity check against `ZERO`.
#[derive(Clone, Copy, Debug)]
pub struct DimensionPadding {
    pub bottom: i32,
    pub top: i32,
    pub explicit: bool,
}

/// vanilla: `JigsawStructure` codec fields.
#[derive(Clone, Debug)]
pub struct JigsawConfig {
    pub start_pool: String,
    pub start_jigsaw_name: Option<String>,
    pub max_depth: i32,
    pub start_height: HeightProvider,
    pub use_expansion_hack: bool,
    pub project_start_to_heightmap: Option<Heightmap>,
    pub max_distance: MaxDistance,
    pub pool_aliases: Vec<PoolAlias>,
    pub padding: DimensionPadding,
    pub liquid: LiquidSettings,
}

impl JigsawConfig {
    pub fn parse(v: &Value, adaptation: TerrainAdjustment) -> PResult<JigsawConfig> {
        let start_pool =
            normalize_id(data::get(v, "start_pool")?.as_str().ok_or_else(|| DfError("inline start_pool is unimplemented".into()))?);
        let max_depth = data::get_i32(v, "size")?;
        if !(0..=20).contains(&max_depth) {
            return Err(DfError("size outside [0, 20]".into()));
        }
        let max_distance = match data::get(v, "max_distance_from_center")? {
            Value::Object(o) => {
                let h = o.get("horizontal").and_then(data::as_i32).ok_or_else(|| DfError("bad max_distance_from_center".into()))?;
                let vv = o.get("vertical").and_then(data::as_i32).unwrap_or(4064);
                MaxDistance { horizontal: h, vertical: vv }
            }
            x => {
                let h = data::as_i32(x).ok_or_else(|| DfError("bad max_distance_from_center".into()))?;
                MaxDistance { horizontal: h, vertical: h }
            }
        };
        if !(1..=128).contains(&max_distance.horizontal) || !(1..=4064).contains(&max_distance.vertical) {
            return Err(DfError("max_distance_from_center out of range".into()));
        }
        let edge = if adaptation == TerrainAdjustment::None { 0 } else { 12 };
        if max_distance.horizontal + edge > 128 {
            return Err(DfError("Horizontal structure size including terrain adaptation must not exceed 128".into()));
        }
        let mut pool_aliases = Vec::new();
        if let Some(a) = v.get("pool_aliases") {
            for b in a.as_array().ok_or_else(|| DfError("pool_aliases must be a list".into()))? {
                pool_aliases.push(PoolAlias::parse(b)?);
            }
        }
        let padding = match v.get("dimension_padding") {
            None => DimensionPadding { bottom: 0, top: 0, explicit: false },
            Some(Value::Object(o)) => DimensionPadding {
                bottom: o.get("bottom").and_then(data::as_i32).unwrap_or(0),
                top: o.get("top").and_then(data::as_i32).unwrap_or(0),
                explicit: true,
            },
            Some(x) => {
                let p = data::as_i32(x).ok_or_else(|| DfError("bad dimension_padding".into()))?;
                DimensionPadding { bottom: p, top: p, explicit: true }
            }
        };
        let liquid = match v.get("liquid_settings") {
            None => LiquidSettings::ApplyWaterlogging,
            Some(s) => s.as_str().and_then(LiquidSettings::parse).ok_or_else(|| DfError("bad liquid_settings".into()))?,
        };
        Ok(JigsawConfig {
            start_pool,
            start_jigsaw_name: v.get("start_jigsaw_name").and_then(|x| x.as_str()).map(normalize_id),
            max_depth,
            start_height: HeightProvider::parse(data::get(v, "start_height")?)?,
            use_expansion_hack: data::get_bool(v, "use_expansion_hack")?,
            project_start_to_heightmap: match v.get("project_start_to_heightmap") {
                None => None,
                Some(h) => Some(Heightmap::parse(h.as_str().ok_or_else(|| DfError("bad heightmap".into()))?)?),
            },
            max_distance,
            pool_aliases,
            padding,
            liquid,
        })
    }
}

/// vanilla: `JigsawJunction`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JigsawJunction {
    pub source_x: i32,
    pub source_ground_y: i32,
    pub source_z: i32,
    pub delta_y: i32,
    pub dest_projection: Projection,
}

/// vanilla: `PoolElementStructurePiece` fields.
#[derive(Clone, Debug)]
pub struct PoolPiece {
    pub element: Arc<PoolElement>,
    pub position: BlockPos,
    pub ground_level_delta: i32,
    pub rotation: Rotation,
    pub junctions: Vec<JigsawJunction>,
    pub liquid: LiquidSettings,
}

fn new_pool_piece(
    element: Arc<PoolElement>,
    position: BlockPos,
    gld: i32,
    rotation: Rotation,
    bb: BoundingBox,
    liquid: LiquidSettings,
) -> StructurePiece {
    StructurePiece {
        ty: PieceType::Jigsaw,
        frame: Frame::new(bb, None),
        gen_depth: 0,
        data: PieceData::Jigsaw(Box::new(PoolPiece {
            element,
            position,
            ground_level_delta: gld,
            rotation,
            junctions: Vec::new(),
            liquid,
        })),
    }
}

fn pool_data(p: &StructurePiece) -> &PoolPiece {
    match &p.data {
        PieceData::Jigsaw(d) => d,
        _ => unreachable!("jigsaw placer only holds pool pieces"),
    }
}
fn pool_data_mut(p: &mut StructurePiece) -> &mut PoolPiece {
    match &mut p.data {
        PieceData::Jigsaw(d) => d,
        _ => unreachable!("jigsaw placer only holds pool pieces"),
    }
}

/// The free volume a child may occupy (vanilla `MutableObject<VoxelShape>`): integer cells of
/// `bound` minus every box in `removed` (all coordinates are whole blocks, so this is exact).
#[derive(Clone, Debug)]
struct Free {
    bound: Option<BoundingBox>,
    removed: Vec<BoundingBox>,
}

impl Free {
    /// `!Shapes.joinIsNotEmpty(free, box.deflate(0.25), ONLY_SECOND)`: every cell of `b` is free.
    fn contains(&self, b: &BoundingBox) -> bool {
        let Some(bound) = self.bound else { return false };
        b.min_x >= bound.min_x
            && b.max_x <= bound.max_x
            && b.min_y >= bound.min_y
            && b.max_y <= bound.max_y
            && b.min_z >= bound.min_z
            && b.max_z <= bound.max_z
            && !self.removed.iter().any(|r| r.intersects(b))
    }
}

/// vanilla: `SequencedPriorityIterator` (highest priority first, FIFO within a priority).
#[derive(Default)]
struct PriorityQueue {
    queues: Vec<(i32, Queue)>,
}

/// (piece index, depth, priority) entries of one priority.
type Queue = VecDeque<(usize, usize, i32)>;

impl PriorityQueue {
    fn add(&mut self, item: (usize, usize, i32), prio: i32) {
        match self.queues.iter_mut().find(|(p, _)| *p == prio) {
            Some((_, q)) => q.push_back(item),
            None => self.queues.push((prio, VecDeque::from([item]))),
        }
    }
    fn next(&mut self) -> Option<(usize, usize, i32)> {
        let best = self.queues.iter_mut().filter(|(_, q)| !q.is_empty()).max_by_key(|(p, _)| *p)?;
        best.1.pop_front()
    }
}

struct Placer<'a, 'c> {
    reg: &'a StructureRegistry,
    loader: Loader<'a>,
    ctx: &'a mut GenCtx<'c>,
    max_depth: i32,
    pieces: Vec<StructurePiece>,
    frees: Vec<Free>,
    placing: PriorityQueue,
    aliases: HashMap<String, String>,
    liquid: LiquidSettings,
    expansion_hack: bool,
}

impl Placer<'_, '_> {
    fn pool(&self, name: &str) -> Option<Arc<Pool>> {
        self.reg.pools.get(&self.loader, name)
    }

    /// vanilla: `JigsawPlacement.Placer.tryPlacingChildren`.
    fn try_placing_children(&mut self, source_idx: usize, context_free: usize, depth: i32) {
        let tm = &self.reg.templates;
        let (source_element, source_pos, source_rot, source_bb) = {
            let p = &self.pieces[source_idx];
            let d = pool_data(p);
            (d.element.clone(), d.position, d.rotation, p.frame.bb)
        };
        let source_rigid = source_element.projection() == Projection::Rigid;
        let mut source_free: Option<usize> = None;
        let source_box_y = source_bb.min_y;
        let jigsaws = source_element.shuffled_jigsaws(tm, source_pos, source_rot, &mut self.ctx.random);
        for source_jigsaw in jigsaws {
            let source_dir = source_jigsaw.front();
            let source_jigsaw_pos = source_jigsaw.pos;
            let target_jigsaw_pos = source_jigsaw_pos.relative(source_dir);
            let source_jigsaw_local_y = source_jigsaw_pos.y - source_box_y;
            let mut source_base_height = i32::MIN;
            let pool_name = lookup(&self.aliases, &source_jigsaw.pool).to_string();
            let Some(target_pool) = self.pool(&pool_name) else { continue };
            if target_pool.size() == 0 && pool_name != "minecraft:empty" {
                continue;
            }
            let fallback_name = target_pool.fallback.clone();
            let Some(fallback) = self.pool(&fallback_name) else { continue };
            if fallback.size() == 0 && fallback_name != "minecraft:empty" {
                continue;
            }
            let attach_inside = source_bb.is_inside_pos(target_jigsaw_pos);
            let children_free = if attach_inside {
                match source_free {
                    Some(f) => f,
                    None => {
                        self.frees.push(Free { bound: Some(source_bb), removed: Vec::new() });
                        let f = self.frees.len() - 1;
                        source_free = Some(f);
                        f
                    }
                }
            } else {
                context_free
            };
            let mut targets: Vec<Arc<PoolElement>> = Vec::new();
            if depth != self.max_depth {
                targets.extend(target_pool.shuffled_templates(&mut self.ctx.random));
            }
            targets.extend(fallback.shuffled_templates(&mut self.ctx.random));
            let placement_priority = source_jigsaw.placement_priority;
            'elements: for target_element in targets {
                if target_element.is_empty() {
                    break;
                }
                for target_rot in Rotation::shuffled(&mut self.ctx.random) {
                    let target_jigsaws = target_element.shuffled_jigsaws(tm, BlockPos::ZERO, target_rot, &mut self.ctx.random);
                    let hack_box = target_element.bounding_box(tm, BlockPos::ZERO, target_rot);
                    let expand_to = if !self.expansion_hack || hack_box.y_span() > 16 {
                        0
                    } else {
                        target_jigsaws
                            .iter()
                            .map(|tj| {
                                if !hack_box.is_inside_pos(tj.pos.relative(tj.front())) {
                                    return 0;
                                }
                                let child = lookup(&self.aliases, &tj.pool).to_string();
                                let child_pool = self.pool(&child);
                                let child_size = child_pool.as_ref().map(|p| p.max_size(tm)).unwrap_or(0);
                                let fb = child_pool.as_ref().and_then(|p| self.pool(&p.fallback));
                                let fb_size = fb.map(|p| p.max_size(tm)).unwrap_or(0);
                                child_size.max(fb_size)
                            })
                            .max()
                            .unwrap_or(0)
                    };
                    for target_jigsaw in &target_jigsaws {
                        if !can_attach(&source_jigsaw, target_jigsaw) {
                            continue;
                        }
                        let target_local = target_jigsaw.pos;
                        let raw_target_pos = target_jigsaw_pos.subtract(target_local);
                        let raw_target_bb = target_element.bounding_box(tm, raw_target_pos, target_rot);
                        let raw_target_y = raw_target_bb.min_y;
                        let target_projection = target_element.projection();
                        let target_rigid = target_projection == Projection::Rigid;
                        let target_local_y = target_local.y;
                        let delta_y = source_jigsaw_local_y - target_local_y + source_jigsaw.front().step_y();
                        let target_box_y = if source_rigid && target_rigid {
                            source_box_y + delta_y
                        } else {
                            if source_base_height == i32::MIN {
                                source_base_height =
                                    self.ctx.first_free_height(source_jigsaw_pos.x, source_jigsaw_pos.z, Heightmap::WorldSurfaceWg);
                            }
                            source_base_height - target_local_y
                        };
                        let y_offset = target_box_y - raw_target_y;
                        let mut target_bb = raw_target_bb.moved(0, y_offset, 0);
                        let target_pos = raw_target_pos.offset(0, y_offset, 0);
                        if expand_to > 0 {
                            let new_size = (expand_to + 1).max(target_bb.max_y - target_bb.min_y);
                            target_bb.encapsulate_pos(BlockPos::new(target_bb.min_x, target_bb.min_y + new_size, target_bb.min_z));
                        }
                        if !self.frees[children_free].contains(&target_bb) {
                            continue;
                        }
                        self.frees[children_free].removed.push(target_bb);
                        let source_gld = pool_data(&self.pieces[source_idx]).ground_level_delta;
                        let target_gld = if target_rigid { source_gld - delta_y } else { target_element.ground_level_delta() };
                        let mut target_piece =
                            new_pool_piece(target_element.clone(), target_pos, target_gld, target_rot, target_bb, self.liquid);
                        let junction_y = if source_rigid {
                            source_box_y + source_jigsaw_local_y
                        } else if target_rigid {
                            target_box_y + target_local_y
                        } else {
                            if source_base_height == i32::MIN {
                                source_base_height =
                                    self.ctx.first_free_height(source_jigsaw_pos.x, source_jigsaw_pos.z, Heightmap::WorldSurfaceWg);
                            }
                            source_base_height + delta_y / 2
                        };
                        pool_data_mut(&mut self.pieces[source_idx]).junctions.push(JigsawJunction {
                            source_x: target_jigsaw_pos.x,
                            source_ground_y: junction_y - source_jigsaw_local_y + source_gld,
                            source_z: target_jigsaw_pos.z,
                            delta_y,
                            dest_projection: target_projection,
                        });
                        pool_data_mut(&mut target_piece).junctions.push(JigsawJunction {
                            source_x: source_jigsaw_pos.x,
                            source_ground_y: junction_y - target_local_y + target_gld,
                            source_z: source_jigsaw_pos.z,
                            delta_y: -delta_y,
                            dest_projection: source_element.projection(),
                        });
                        self.pieces.push(target_piece);
                        let idx = self.pieces.len() - 1;
                        if depth + 1 > self.max_depth {
                            break 'elements;
                        }
                        self.placing.add((idx, children_free, depth + 1), placement_priority);
                        break 'elements;
                    }
                }
            }
        }
    }
}

/// vanilla: `JigsawBlock.canAttach`.
pub fn can_attach(source: &JigsawInfo, target: &JigsawInfo) -> bool {
    let (sf, tf) = (source.front(), target.front());
    let (st, tt) = (source.top(), target.top());
    let rollable = source.joint == JointType::Rollable;
    sf == tf.opposite() && (rollable || st == tt) && target.name.as_ref().is_none_or(|n| *n == source.target)
}

/// vanilla: `JigsawStructure.findGenerationPoint` + `JigsawPlacement.addPieces`.
pub fn find_generation_point<'s>(ctx: &mut GenCtx<'_>, cfg: Arc<JigsawConfig>) -> Option<GenerationStub<'s>> {
    let g = ctx.g;
    let gc = g.gen_context();
    let height = cfg.start_height.sample(&mut ctx.random, &gc);
    let position = BlockPos::new(ctx.min_block_x(), height, ctx.min_block_z());
    let aliases = alias_lookup(&cfg.pool_aliases, position, ctx.seed());
    let reg = &*g.reg;
    let loader = reg.loader();
    let tm = &reg.templates;
    let center_rotation = Rotation::random(&mut ctx.random);
    let start = lookup(&aliases, &cfg.start_pool).to_string();
    let center_pool = reg.pools.get(&loader, &start).or_else(|| reg.pools.get(&loader, &cfg.start_pool))?;
    let center_element = center_pool.random_template(&mut ctx.random);
    if center_element.is_empty() {
        return None;
    }
    let anchored = match &cfg.start_jigsaw_name {
        Some(name) => {
            let j = center_element.shuffled_jigsaws(tm, position, center_rotation, &mut ctx.random);
            match j.iter().find(|j| j.name.as_deref() == Some(name.as_str())) {
                Some(j) => j.pos,
                None => {
                    eprintln!("mc-worldgen: no starting jigsaw {name} found in start pool {}", cfg.start_pool);
                    return None;
                }
            }
        }
        None => position,
    };
    let local_anchor = anchored.subtract(position);
    let adjusted = position.subtract(local_anchor);
    let center_bb = center_element.bounding_box(tm, adjusted, center_rotation);
    let mut center =
        new_pool_piece(center_element.clone(), adjusted, center_element.ground_level_delta(), center_rotation, center_bb, cfg.liquid);
    let center_x = (center_bb.max_x + center_bb.min_x) / 2;
    let center_z = (center_bb.max_z + center_bb.min_z) / 2;
    let bottom_y = match cfg.project_start_to_heightmap {
        None => adjusted.y,
        Some(hm) => {
            if !ctx.could_structure_exist_in_column(center_x, center_z, g.min_y(), g.max_y()) {
                return None;
            }
            position.y + ctx.first_free_height(center_x, center_z, hm)
        }
    };
    let old_ground = center_bb.min_y + pool_data(&center).ground_level_delta;
    center.move_by(0, bottom_y - old_ground, 0);
    let bb = center.frame.bb;
    if cfg.padding.explicit {
        let min_pad = g.min_y() + cfg.padding.bottom;
        let max_pad = g.max_y() - cfg.padding.top;
        if bb.min_y < min_pad || bb.max_y > max_pad {
            return None;
        }
    }
    let center_y = bottom_y + local_anchor.y;
    let max_depth = cfg.max_depth;
    Some(GenerationStub {
        position: BlockPos::new(center_x, center_y, center_z),
        pieces: StubPieces::Deferred(Box::new(move |ctx: &mut GenCtx<'_>| {
            if max_depth <= 0 {
                return Vec::new();
            }
            let g = ctx.g;
            let h = cfg.max_distance.horizontal;
            let v = cfg.max_distance.vertical;
            let min_y = (center_y - v).max(g.min_y() + cfg.padding.bottom);
            let max_y_excl = (center_y + v + 1).min(g.max_y() + 1 - cfg.padding.top);
            let bound = if max_y_excl > min_y {
                Some(BoundingBox::new(center_x - h, min_y, center_z - h, center_x + h, max_y_excl - 1, center_z + h))
            } else {
                None
            };
            let reg = &*g.reg;
            let mut placer = Placer {
                reg,
                loader: reg.loader(),
                ctx,
                max_depth,
                pieces: vec![center],
                frees: vec![Free { bound, removed: vec![bb] }],
                placing: PriorityQueue::default(),
                aliases,
                liquid: cfg.liquid,
                expansion_hack: cfg.use_expansion_hack,
            };
            placer.try_placing_children(0, 0, 0);
            while let Some((idx, free, depth)) = placer.placing.next() {
                placer.try_placing_children(idx, free, depth);
            }
            placer.pieces
        })),
    })
}

/// Junction data of a piece (empty for non-pool pieces).
pub fn junctions(p: &StructurePiece) -> &[JigsawJunction] {
    match &p.data {
        PieceData::Jigsaw(d) => &d.junctions,
        _ => &[],
    }
}

#[allow(dead_code)]
fn unused(_: Direction) {}
