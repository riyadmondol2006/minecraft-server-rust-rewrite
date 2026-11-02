//! vanilla: `StructureTemplate`, `StructureTemplateManager`, `StructurePlaceSettings`,
//! `TemplateStructurePiece` (data side; block placement lives in `template_place`).

use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex};

use mc_data::{Block, BlockState};
use mc_nbt::{Compound, Tag};
use mc_registry::ResourceSource;

use super::block;
use super::geom::{BlockPos, BoundingBox, Direction, FrontAndTop, Mirror, Rotation};
use crate::density::parse::normalize_id;

/// vanilla: `StructureTemplate.StructureBlockInfo`.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockInfo {
    pub pos: BlockPos,
    pub state: BlockState,
    pub nbt: Option<Compound>,
}

/// vanilla: `StructureTemplate.StructureEntityInfo`.
#[derive(Clone, Debug)]
pub struct EntityInfo {
    pub pos: [f64; 3],
    pub block_pos: BlockPos,
    pub nbt: Compound,
}

/// vanilla: `JigsawBlockEntity.JointType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JointType {
    Rollable,
    Aligned,
}

/// vanilla: `StructureTemplate.JigsawBlockInfo`.
#[derive(Clone, Debug)]
pub struct JigsawInfo {
    pub pos: BlockPos,
    pub state: BlockState,
    pub joint: JointType,
    /// `None` only for the synthetic jigsaw of feature pool elements.
    pub name: Option<String>,
    pub pool: String,
    pub target: String,
    pub placement_priority: i32,
    pub selection_priority: i32,
}

impl JigsawInfo {
    pub fn orientation(&self) -> FrontAndTop {
        self.state.get("orientation").and_then(FrontAndTop::parse).unwrap_or(FrontAndTop { front: Direction::North, top: Direction::Up })
    }
    pub fn front(&self) -> Direction {
        self.orientation().front
    }
    pub fn top(&self) -> Direction {
        self.orientation().top
    }
}

/// One palette: blocks in vanilla order (full blocks, other blocks, block entities; each sorted
/// by y, x, z).
#[derive(Debug)]
pub struct Palette {
    pub blocks: Vec<BlockInfo>,
    by_block: Mutex<HashMap<Block, Arc<Vec<BlockInfo>>>>,
    jigsaws: std::sync::OnceLock<Vec<JigsawInfo>>,
}

impl Palette {
    fn new(blocks: Vec<BlockInfo>) -> Self {
        Palette { blocks, by_block: Mutex::new(HashMap::new()), jigsaws: std::sync::OnceLock::new() }
    }
    /// vanilla: `Palette.blocks(Block)`.
    pub fn blocks_of(&self, b: Block) -> Arc<Vec<BlockInfo>> {
        let mut m = self.by_block.lock().unwrap_or_else(|e| e.into_inner());
        m.entry(b).or_insert_with(|| Arc::new(self.blocks.iter().filter(|i| i.state.block() == b).cloned().collect())).clone()
    }
    /// vanilla: `Palette.jigsaws()`.
    pub fn jigsaws(&self) -> &[JigsawInfo] {
        self.jigsaws.get_or_init(|| self.blocks_of(block::block("minecraft:jigsaw")).iter().map(parse_jigsaw).collect())
    }
}

fn nbt_str(c: &Compound, k: &str) -> Option<String> {
    c.get(k).and_then(|t| t.as_str()).map(|s| s.to_string())
}

/// vanilla: `JigsawBlockInfo.parse`.
fn parse_jigsaw(info: &BlockInfo) -> JigsawInfo {
    let empty = Compound::new();
    let nbt = info.nbt.as_ref().unwrap_or(&empty);
    let front = info.state.get("orientation").and_then(FrontAndTop::parse).map(|o| o.front).unwrap_or(Direction::North);
    let joint = match nbt.get("joint").and_then(|t| t.as_str()) {
        Some("rollable") => JointType::Rollable,
        Some("aligned") => JointType::Aligned,
        _ => {
            if front.is_horizontal() {
                JointType::Aligned
            } else {
                JointType::Rollable
            }
        }
    };
    let id = |k: &str| nbt_str(nbt, k).map(|s| normalize_id(&s)).unwrap_or_else(|| "minecraft:empty".to_string());
    JigsawInfo {
        pos: info.pos,
        state: info.state,
        joint,
        name: Some(id("name")),
        pool: id("pool"),
        target: id("target"),
        placement_priority: nbt.get("placement_priority").and_then(|t| t.as_i32()).unwrap_or(0),
        selection_priority: nbt.get("selection_priority").and_then(|t| t.as_i32()).unwrap_or(0),
    }
}

/// vanilla: `StructureTemplate`.
#[derive(Debug)]
pub struct Template {
    pub name: String,
    pub size: [i32; 3],
    pub palettes: Vec<Palette>,
    pub entities: Vec<EntityInfo>,
}

/// vanilla: `NbtUtils.readBlockState` (26.3 keys `id` / `properties`; unknown blocks become air,
/// invalid properties are ignored).
pub fn read_block_state(c: &Compound) -> BlockState {
    let Some(name) = c.get("id").and_then(|t| t.as_str()) else { return BlockState::AIR };
    let Some(b) = Block::from_name(&normalize_id(name)) else { return BlockState::AIR };
    let mut s = b.default_state();
    if let Some(props) = c.get("properties").and_then(|t| t.as_compound()) {
        for (k, v) in props {
            if let Some(v) = v.as_str()
                && let Some(n) = s.with(k, v)
            {
                s = n;
            }
        }
    }
    s
}

fn int_list(t: Option<&Tag>) -> [i32; 3] {
    let mut out = [0; 3];
    if let Some(l) = t.and_then(|t| t.as_list()) {
        for (i, o) in out.iter_mut().enumerate() {
            *o = l.get(i).and_then(|t| t.as_i32()).unwrap_or(0);
        }
    }
    out
}

impl Template {
    /// vanilla: `StructureTemplate.load` (templates in 26.3 data are at the current data version).
    pub fn load(name: &str, root: &Compound) -> Template {
        let size = int_list(root.get("size"));
        let empty = mc_nbt::List::Empty;
        let blocks = root.get("blocks").and_then(|t| t.as_list()).unwrap_or(&empty);
        let mut palettes = Vec::new();
        if let Some(pl) = root.get("palettes").and_then(|t| t.as_list()) {
            for p in pl.iter() {
                if let Tag::List(l) = p {
                    palettes.push(Self::load_palette(&l, blocks));
                } else {
                    palettes.push(Self::load_palette(&mc_nbt::List::Empty, blocks));
                }
            }
        } else {
            let p = root.get("palette").and_then(|t| t.as_list()).unwrap_or(&empty);
            palettes.push(Self::load_palette(p, blocks));
        }
        let mut entities = Vec::new();
        if let Some(el) = root.get("entities").and_then(|t| t.as_list()) {
            for e in el.as_compounds() {
                let mut pos = [0.0; 3];
                if let Some(l) = e.get("pos").and_then(|t| t.as_list()) {
                    for (i, p) in pos.iter_mut().enumerate() {
                        *p = l.get(i).and_then(|t| t.as_f64()).unwrap_or(0.0);
                    }
                }
                let bp = int_list(e.get("blockPos"));
                if let Some(nbt) = e.get("nbt").and_then(|t| t.as_compound()) {
                    entities.push(EntityInfo { pos, block_pos: BlockPos::new(bp[0], bp[1], bp[2]), nbt: nbt.clone() });
                }
            }
        }
        Template { name: name.to_string(), size, palettes, entities }
    }

    fn load_palette(palette: &mc_nbt::List, blocks: &mc_nbt::List) -> Palette {
        let states: Vec<BlockState> = palette.as_compounds().iter().map(read_block_state).collect();
        let mut full = Vec::new();
        let mut entities = Vec::new();
        let mut other = Vec::new();
        for b in blocks.as_compounds() {
            let p = int_list(b.get("pos"));
            let idx = b.get("state").and_then(|t| t.as_i32()).unwrap_or(0);
            let state = if idx >= 0 { states.get(idx as usize).copied().unwrap_or(BlockState::AIR) } else { BlockState::AIR };
            let nbt = b.get("nbt").and_then(|t| t.as_compound()).cloned();
            let info = BlockInfo { pos: BlockPos::new(p[0], p[1], p[2]), state, nbt };
            if info.nbt.is_some() {
                entities.push(info);
            } else if !block::has_dynamic_shape(state) && block::collision_full(state) {
                full.push(info);
            } else {
                other.push(info);
            }
        }
        let key = |i: &BlockInfo| (i.pos.y, i.pos.x, i.pos.z);
        full.sort_by_key(key);
        other.sort_by_key(key);
        entities.sort_by_key(key);
        full.extend(other);
        full.extend(entities);
        Palette::new(full)
    }

    /// vanilla: `getSize(rotation)`.
    pub fn size_rotated(&self, r: Rotation) -> [i32; 3] {
        match r {
            Rotation::Clockwise90 | Rotation::CounterClockwise90 => [self.size[2], self.size[1], self.size[0]],
            _ => self.size,
        }
    }

    /// vanilla: `StructurePlaceSettings.getRandomPalette` (positional random).
    pub fn palette_for(&self, settings: &PlaceSettings, pos: BlockPos) -> Option<&Palette> {
        self.palette_with(pos, &mut SettingsRng::Positional, settings)
    }

    /// vanilla: `StructurePlaceSettings.getRandomPalette` with the settings' random (`nextInt`
    /// is drawn even for a single palette).
    pub fn palette_with(&self, pos: BlockPos, rng: &mut SettingsRng<'_>, _settings: &PlaceSettings) -> Option<&Palette> {
        let n = self.palettes.len();
        if n == 0 {
            return None;
        }
        let i = rng.with(pos, |r| r.next_int_bound(n as i32)) as usize;
        self.palettes.get(i)
    }

    /// vanilla: `StructureTemplate.getJigsaws(position, rotation)`.
    pub fn jigsaws(&self, position: BlockPos, rotation: Rotation) -> Vec<JigsawInfo> {
        let settings = PlaceSettings { rotation, ..PlaceSettings::default() };
        let Some(p) = self.palette_for(&settings, position) else { return Vec::new() };
        p.jigsaws()
            .iter()
            .map(|j| JigsawInfo {
                pos: transform(j.pos, settings.mirror, settings.rotation, settings.pivot).add(position),
                state: block::rotate(j.state, rotation),
                ..j.clone()
            })
            .collect()
    }

    /// vanilla: `StructureTemplate.getBoundingBox(settings, position)`.
    pub fn bounding_box(&self, settings: &PlaceSettings, position: BlockPos) -> BoundingBox {
        bounding_box_of(position, settings.rotation, settings.pivot, settings.mirror, self.size)
    }

    /// vanilla: `filterBlocks(position, settings, block, absolute)`.
    pub fn filter_blocks(&self, position: BlockPos, settings: &PlaceSettings, b: Block, absolute: bool) -> Vec<BlockInfo> {
        let Some(p) = self.palette_for(settings, position) else { return Vec::new() };
        let mut out = Vec::new();
        for info in p.blocks_of(b).iter() {
            let pos =
                if absolute { transform(info.pos, settings.mirror, settings.rotation, settings.pivot).add(position) } else { info.pos };
            if settings.bounding_box.is_none_or(|bb| bb.is_inside_pos(pos)) {
                out.push(BlockInfo { pos, state: block::rotate(info.state, settings.rotation), nbt: info.nbt.clone() });
            }
        }
        out
    }

    /// vanilla: `getZeroPositionWithTransform(zeroPos, mirror, rotation)`.
    pub fn zero_position_with_transform(&self, zero: BlockPos, mirror: Mirror, rotation: Rotation) -> BlockPos {
        zero_position_with_transform(zero, mirror, rotation, self.size[0], self.size[2])
    }
}

/// vanilla: `StructureTemplate.getZeroPositionWithTransform` (static).
pub fn zero_position_with_transform(zero: BlockPos, mirror: Mirror, rotation: Rotation, size_x: i32, size_z: i32) -> BlockPos {
    let sx = size_x - 1;
    let sz = size_z - 1;
    let mx = if mirror == Mirror::FrontBack { sx } else { 0 };
    let mz = if mirror == Mirror::LeftRight { sz } else { 0 };
    match rotation {
        Rotation::CounterClockwise90 => zero.offset(mz, 0, sx - mx),
        Rotation::Clockwise90 => zero.offset(sz - mz, 0, mx),
        Rotation::Clockwise180 => zero.offset(sx - mx, 0, sz - mz),
        Rotation::None => zero.offset(mx, 0, mz),
    }
}

/// vanilla: `StructureTemplate.getBoundingBox(position, rotation, pivot, mirror, size)`.
pub fn bounding_box_of(position: BlockPos, rotation: Rotation, pivot: BlockPos, mirror: Mirror, size: [i32; 3]) -> BoundingBox {
    let delta = BlockPos::new(size[0] - 1, size[1] - 1, size[2] - 1);
    let c1 = transform(BlockPos::ZERO, mirror, rotation, pivot);
    let c2 = transform(delta, mirror, rotation, pivot);
    let mut bb = BoundingBox::from_corners(c1, c2);
    bb.move_by(position.x, position.y, position.z);
    bb
}

/// vanilla: `StructureTemplate.transform(BlockPos, ...)` / `calculateRelativePosition`.
pub fn transform(pos: BlockPos, mirror: Mirror, rotation: Rotation, pivot: BlockPos) -> BlockPos {
    let (mut x, y, mut z) = (pos.x, pos.y, pos.z);
    match mirror {
        Mirror::LeftRight => z = -z,
        Mirror::FrontBack => x = -x,
        Mirror::None => {}
    }
    let (px, pz) = (pivot.x, pivot.z);
    match rotation {
        Rotation::CounterClockwise90 => BlockPos::new(px - pz + z, y, px + pz - x),
        Rotation::Clockwise90 => BlockPos::new(px + pz - z, y, pz - px + x),
        Rotation::Clockwise180 => BlockPos::new(px + px - x, y, pz + pz - z),
        Rotation::None => BlockPos::new(x, y, z),
    }
}

/// vanilla: `StructureTemplate.transform(Vec3, ...)`.
pub fn transform_vec(pos: [f64; 3], mirror: Mirror, rotation: Rotation, pivot: BlockPos) -> [f64; 3] {
    let [mut x, y, mut z] = pos;
    match mirror {
        Mirror::LeftRight => z = 1.0 - z,
        Mirror::FrontBack => x = 1.0 - x,
        Mirror::None => {}
    }
    let (px, pz) = (pivot.x, pivot.z);
    match rotation {
        Rotation::CounterClockwise90 => [(px - pz) as f64 + z, y, (px + pz + 1) as f64 - x],
        Rotation::Clockwise90 => [(px + pz + 1) as f64 - z, y, (pz - px) as f64 + x],
        Rotation::Clockwise180 => [(px + px + 1) as f64 - x, y, (pz + pz + 1) as f64 - z],
        Rotation::None => [x, y, z],
    }
}

/// vanilla: `LiquidSettings`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiquidSettings {
    ApplyWaterlogging,
    IgnoreWaterlogging,
}

impl LiquidSettings {
    pub fn parse(s: &str) -> Option<LiquidSettings> {
        match s {
            "apply_waterlogging" => Some(LiquidSettings::ApplyWaterlogging),
            "ignore_waterlogging" => Some(LiquidSettings::IgnoreWaterlogging),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            LiquidSettings::ApplyWaterlogging => "apply_waterlogging",
            LiquidSettings::IgnoreWaterlogging => "ignore_waterlogging",
        }
    }
}

/// vanilla: `StructurePlaceSettings`.
#[derive(Clone, Debug)]
pub struct PlaceSettings {
    pub mirror: Mirror,
    pub rotation: Rotation,
    pub pivot: BlockPos,
    pub ignore_entities: bool,
    pub bounding_box: Option<BoundingBox>,
    /// vanilla `setRandom(random)` with the random later passed to `placeInWorld` (the only use in
    /// 26.3: `FossilFeature`, `TemplateFeature`): palette choice and processors draw from that
    /// shared random. `false` = positional `RandomSource.create(getSeed(pos))` per call.
    pub explicit_random: bool,
    pub known_shape: bool,
    pub finalize_entities: bool,
    pub liquid: LiquidSettings,
    pub processors: Vec<Arc<super::processor::Processor>>,
}

impl Default for PlaceSettings {
    fn default() -> Self {
        PlaceSettings {
            mirror: Mirror::None,
            rotation: Rotation::None,
            pivot: BlockPos::ZERO,
            ignore_entities: false,
            bounding_box: None,
            explicit_random: false,
            known_shape: false,
            finalize_entities: false,
            liquid: LiquidSettings::ApplyWaterlogging,
            processors: Vec::new(),
        }
    }
}

/// vanilla: `StructurePlaceSettings.getRandom(pos)` — the explicit random of `setRandom` (shared,
/// stateful), or a fresh `RandomSource.create(Mth.getSeed(pos))` per call.
pub enum SettingsRng<'a> {
    Positional,
    Explicit(&'a mut dyn super::rand::Rng),
}

impl SettingsRng<'_> {
    pub fn with<T>(&mut self, pos: BlockPos, f: impl FnOnce(&mut dyn super::rand::Rng) -> T) -> T {
        match self {
            SettingsRng::Positional => {
                let mut r = super::rand::legacy(crate::mth::get_seed(pos.x, pos.y, pos.z));
                f(&mut r)
            }
            SettingsRng::Explicit(r) => f(&mut **r),
        }
    }
}

impl PlaceSettings {
    pub fn should_apply_waterlogging(&self) -> bool {
        self.liquid == LiquidSettings::ApplyWaterlogging
    }
}

/// vanilla: `StructureTemplateManager` reading `data/<ns>/structure/<path>.nbt` (gzip) through
/// a `ResourceSource`, caching parsed templates.
pub struct TemplateManager {
    source: Arc<dyn ResourceSource>,
    cache: Mutex<HashMap<String, Option<Arc<Template>>>>,
}

/// Size limits for template files (decompressed bytes).
const MAX_TEMPLATE_BYTES: u64 = 64 * 1024 * 1024;

impl TemplateManager {
    pub fn new(source: Arc<dyn ResourceSource>) -> Self {
        TemplateManager { source, cache: Mutex::new(HashMap::new()) }
    }

    /// vanilla: `getOrCreate` — a missing or unreadable template yields an empty template, like
    /// vanilla (which logs and creates a blank one).
    pub fn get(&self, name: &str) -> Arc<Template> {
        let id = normalize_id(name);
        if let Some(t) = self.cache.lock().unwrap_or_else(|e| e.into_inner()).get(&id) {
            if let Some(t) = t {
                return t.clone();
            }
            return Arc::new(Template { name: id, size: [0; 3], palettes: Vec::new(), entities: Vec::new() });
        }
        let loaded = self.load(&id).map(Arc::new);
        if let Err(e) = &loaded {
            eprintln!("mc-worldgen: couldn't load structure template {id}: {e}");
        }
        let entry = loaded.ok();
        self.cache.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone(), entry.clone());
        entry.unwrap_or_else(|| Arc::new(Template { name: id, size: [0; 3], palettes: Vec::new(), entities: Vec::new() }))
    }

    fn load(&self, id: &str) -> Result<Template, String> {
        load_template(&*self.source, id)
    }
}

/// Read and parse `data/<ns>/structure/<path>.nbt` (gzip NBT) from `source` (vanilla
/// `StructureTemplateManager.loadFromResource`), bounded in size.
pub fn load_template(source: &dyn ResourceSource, id: &str) -> Result<Template, String> {
    let id = normalize_id(id);
    let (ns, path) = id.split_once(':').unwrap_or(("minecraft", &id));
    let file = format!("data/{ns}/structure/{path}.nbt");
    let raw = source.read(&file).ok_or_else(|| format!("missing {file}"))?;
    let mut data = Vec::new();
    flate2::read::GzDecoder::new(&raw[..]).take(MAX_TEMPLATE_BYTES + 1).read_to_end(&mut data).map_err(|e| format!("{file}: {e}"))?;
    if data.len() as u64 > MAX_TEMPLATE_BYTES {
        return Err(format!("{file}: too large"));
    }
    let limits = mc_nbt::ReadLimits { max_depth: 512, max_bytes: 512 * 1024 * 1024 };
    let (_, tag, _) = mc_nbt::read_named(&data, limits).map_err(|e| format!("{file}: {e}"))?;
    let root = tag.as_compound().ok_or_else(|| format!("{file}: root is not a compound"))?;
    Ok(Template::load(&id, root))
}

/// vanilla: `TemplateStructurePiece` fields (template name, position, place settings) plus the
/// per-structure extra data of its subclasses.
#[derive(Clone, Debug)]
pub struct TemplatePiece {
    pub template_name: String,
    pub template: Arc<Template>,
    pub settings: PlaceSettings,
    pub template_position: BlockPos,
    pub extra: TemplateExtra,
}

/// Subclass-specific fields of template pieces.
#[derive(Clone, Debug)]
pub enum TemplateExtra {
    Igloo,
    Shipwreck { beached: bool, height_adjusted: bool },
    OceanRuin { biome_temp_warm: bool, integrity: f32, is_large: bool },
    RuinedPortal(super::structures::ruined_portal::PieceProps),
    EndCity { overwrite: bool },
    Mansion,
    NetherFossil,
}

/// vanilla: `TemplateStructurePiece(type, genDepth, manager, location, name, settings, position)`
#[allow(clippy::too_many_arguments)]
/// (bounding box from the template, orientation NORTH).
pub fn new_template_piece(
    ty: super::piece::PieceType,
    gen_depth: i32,
    tm: &TemplateManager,
    location: &str,
    template_name: &str,
    settings: PlaceSettings,
    position: BlockPos,
    extra: TemplateExtra,
) -> super::piece::StructurePiece {
    let template = tm.get(location);
    let bb = template.bounding_box(&settings, position);
    super::piece::StructurePiece {
        ty,
        frame: super::piece::Frame::new(bb, Some(Direction::North)),
        gen_depth,
        data: super::piece::PieceData::Template(Box::new(TemplatePiece {
            template_name: template_name.to_string(),
            template,
            settings,
            template_position: position,
            extra,
        })),
    }
}

/// Template piece data of a piece (panics for other piece kinds; callers know the type).
pub fn template_data(p: &super::piece::StructurePiece) -> &TemplatePiece {
    match &p.data {
        super::piece::PieceData::Template(t) => t,
        _ => unreachable!("not a template piece"),
    }
}
