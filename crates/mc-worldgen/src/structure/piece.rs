//! vanilla: `StructurePiece` — common piece state (type, bounding box, orientation, generation
//! depth) and the block placement helpers shared by the hand-written structures.

use std::sync::OnceLock;

use mc_data::{Block, BlockState};

use super::Heightmap;
use super::block::{self, block as blk};
use super::geom::{BlockPos, BoundingBox, Direction, Mirror, Rotation};
use super::level::{ScheduledTick, StructureLevel};
use super::rand::Rng;

/// vanilla: `StructurePieceType` registry ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PieceType {
    MineShaftCorridor,
    MineShaftCrossing,
    MineShaftRoom,
    MineShaftStairs,
    NetherFortressBridgeCrossing,
    NetherFortressBridgeEndFiller,
    NetherFortressBridgeStraight,
    NetherFortressCastleCorridorStairs,
    NetherFortressCastleCorridorTBalcony,
    NetherFortressCastleEntrance,
    NetherFortressCastleSmallCorridorCrossing,
    NetherFortressCastleSmallCorridorLeftTurn,
    NetherFortressCastleSmallCorridor,
    NetherFortressCastleSmallCorridorRightTurn,
    NetherFortressCastleStalkRoom,
    NetherFortressMonsterThrone,
    NetherFortressRoomCrossing,
    NetherFortressStairsRoom,
    NetherFortressStart,
    StrongholdChestCorridor,
    StrongholdFillerCorridor,
    StrongholdFiveCrossing,
    StrongholdLeftTurn,
    StrongholdLibrary,
    StrongholdPortalRoom,
    StrongholdPrisonHall,
    StrongholdRightTurn,
    StrongholdRoomCrossing,
    StrongholdStairsDown,
    StrongholdStart,
    StrongholdStraight,
    StrongholdStraightStairsDown,
    JunglePyramidPiece,
    OceanRuin,
    Igloo,
    RuinedPortal,
    SwamplandHut,
    DesertPyramidPiece,
    OceanMonumentBuilding,
    OceanMonumentCoreRoom,
    OceanMonumentDoubleXRoom,
    OceanMonumentDoubleXYRoom,
    OceanMonumentDoubleYRoom,
    OceanMonumentDoubleYZRoom,
    OceanMonumentDoubleZRoom,
    OceanMonumentEntryRoom,
    OceanMonumentPenthouse,
    OceanMonumentSimpleRoom,
    OceanMonumentSimpleTopRoom,
    OceanMonumentWingRoom,
    EndCityPiece,
    WoodlandMansionPiece,
    BuriedTreasurePiece,
    ShipwreckPiece,
    NetherFossil,
    Jigsaw,
}

impl PieceType {
    /// Registry path (`StructurePieceType` id, lower-cased like vanilla's registration).
    /// Inverse of [`PieceType::id`] (`id` without namespace).
    pub fn from_id(id: &str) -> Option<PieceType> {
        use PieceType::*;
        Some(match id {
            "mscorridor" => MineShaftCorridor,
            "mscrossing" => MineShaftCrossing,
            "msroom" => MineShaftRoom,
            "msstairs" => MineShaftStairs,
            "nebcr" => NetherFortressBridgeCrossing,
            "nebef" => NetherFortressBridgeEndFiller,
            "nebs" => NetherFortressBridgeStraight,
            "neccs" => NetherFortressCastleCorridorStairs,
            "nectb" => NetherFortressCastleCorridorTBalcony,
            "nece" => NetherFortressCastleEntrance,
            "nescsc" => NetherFortressCastleSmallCorridorCrossing,
            "nesclt" => NetherFortressCastleSmallCorridorLeftTurn,
            "nesc" => NetherFortressCastleSmallCorridor,
            "nescrt" => NetherFortressCastleSmallCorridorRightTurn,
            "necsr" => NetherFortressCastleStalkRoom,
            "nemt" => NetherFortressMonsterThrone,
            "nerc" => NetherFortressRoomCrossing,
            "nesr" => NetherFortressStairsRoom,
            "nestart" => NetherFortressStart,
            "shcc" => StrongholdChestCorridor,
            "shfc" => StrongholdFillerCorridor,
            "sh5c" => StrongholdFiveCrossing,
            "shlt" => StrongholdLeftTurn,
            "shli" => StrongholdLibrary,
            "shpr" => StrongholdPortalRoom,
            "shph" => StrongholdPrisonHall,
            "shrt" => StrongholdRightTurn,
            "shrc" => StrongholdRoomCrossing,
            "shsd" => StrongholdStairsDown,
            "shstart" => StrongholdStart,
            "shs" => StrongholdStraight,
            "shssd" => StrongholdStraightStairsDown,
            "tejp" => JunglePyramidPiece,
            "orp" => OceanRuin,
            "iglu" => Igloo,
            "rupo" => RuinedPortal,
            "tesh" => SwamplandHut,
            "tedp" => DesertPyramidPiece,
            "omb" => OceanMonumentBuilding,
            "omcr" => OceanMonumentCoreRoom,
            "omdxr" => OceanMonumentDoubleXRoom,
            "omdxyr" => OceanMonumentDoubleXYRoom,
            "omdyr" => OceanMonumentDoubleYRoom,
            "omdyzr" => OceanMonumentDoubleYZRoom,
            "omdzr" => OceanMonumentDoubleZRoom,
            "omentry" => OceanMonumentEntryRoom,
            "ompenthouse" => OceanMonumentPenthouse,
            "omsimple" => OceanMonumentSimpleRoom,
            "omsimplet" => OceanMonumentSimpleTopRoom,
            "omwr" => OceanMonumentWingRoom,
            "ecp" => EndCityPiece,
            "wmp" => WoodlandMansionPiece,
            "btp" => BuriedTreasurePiece,
            "shipwreck" => ShipwreckPiece,
            "nefos" => NetherFossil,
            "jigsaw" => Jigsaw,
            _ => return None,
        })
    }

    pub fn id(self) -> &'static str {
        use PieceType::*;
        match self {
            MineShaftCorridor => "mscorridor",
            MineShaftCrossing => "mscrossing",
            MineShaftRoom => "msroom",
            MineShaftStairs => "msstairs",
            NetherFortressBridgeCrossing => "nebcr",
            NetherFortressBridgeEndFiller => "nebef",
            NetherFortressBridgeStraight => "nebs",
            NetherFortressCastleCorridorStairs => "neccs",
            NetherFortressCastleCorridorTBalcony => "nectb",
            NetherFortressCastleEntrance => "nece",
            NetherFortressCastleSmallCorridorCrossing => "nescsc",
            NetherFortressCastleSmallCorridorLeftTurn => "nesclt",
            NetherFortressCastleSmallCorridor => "nesc",
            NetherFortressCastleSmallCorridorRightTurn => "nescrt",
            NetherFortressCastleStalkRoom => "necsr",
            NetherFortressMonsterThrone => "nemt",
            NetherFortressRoomCrossing => "nerc",
            NetherFortressStairsRoom => "nesr",
            NetherFortressStart => "nestart",
            StrongholdChestCorridor => "shcc",
            StrongholdFillerCorridor => "shfc",
            StrongholdFiveCrossing => "sh5c",
            StrongholdLeftTurn => "shlt",
            StrongholdLibrary => "shli",
            StrongholdPortalRoom => "shpr",
            StrongholdPrisonHall => "shph",
            StrongholdRightTurn => "shrt",
            StrongholdRoomCrossing => "shrc",
            StrongholdStairsDown => "shsd",
            StrongholdStart => "shstart",
            StrongholdStraight => "shs",
            StrongholdStraightStairsDown => "shssd",
            JunglePyramidPiece => "tejp",
            OceanRuin => "orp",
            Igloo => "iglu",
            RuinedPortal => "rupo",
            SwamplandHut => "tesh",
            DesertPyramidPiece => "tedp",
            OceanMonumentBuilding => "omb",
            OceanMonumentCoreRoom => "omcr",
            OceanMonumentDoubleXRoom => "omdxr",
            OceanMonumentDoubleXYRoom => "omdxyr",
            OceanMonumentDoubleYRoom => "omdyr",
            OceanMonumentDoubleYZRoom => "omdyzr",
            OceanMonumentDoubleZRoom => "omdzr",
            OceanMonumentEntryRoom => "omentry",
            OceanMonumentPenthouse => "ompenthouse",
            OceanMonumentSimpleRoom => "omsimple",
            OceanMonumentSimpleTopRoom => "omsimplet",
            OceanMonumentWingRoom => "omwr",
            EndCityPiece => "ecp",
            WoodlandMansionPiece => "wmp",
            BuriedTreasurePiece => "btp",
            ShipwreckPiece => "shipwreck",
            NetherFossil => "nefos",
            Jigsaw => "jigsaw",
        }
    }
}

/// Orientation-derived transform shared by all hand-written pieces (vanilla `StructurePiece`
/// fields `boundingBox`, `orientation`, `mirror`, `rotation`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub bb: BoundingBox,
    pub orientation: Option<Direction>,
    pub mirror: Mirror,
    pub rotation: Rotation,
}

impl Frame {
    pub fn new(bb: BoundingBox, orientation: Option<Direction>) -> Frame {
        let mut f = Frame { bb, orientation: None, mirror: Mirror::None, rotation: Rotation::None };
        f.set_orientation(orientation);
        f
    }
    /// vanilla: `StructurePiece.setOrientation`.
    pub fn set_orientation(&mut self, o: Option<Direction>) {
        self.orientation = o;
        let (m, r) = match o {
            None => (Mirror::None, Rotation::None),
            Some(Direction::South) => (Mirror::LeftRight, Rotation::None),
            Some(Direction::West) => (Mirror::LeftRight, Rotation::Clockwise90),
            Some(Direction::East) => (Mirror::None, Rotation::Clockwise90),
            Some(_) => (Mirror::None, Rotation::None),
        };
        self.mirror = m;
        self.rotation = r;
    }
    pub fn world_x(&self, x: i32, z: i32) -> i32 {
        match self.orientation {
            None => x,
            Some(Direction::North) | Some(Direction::South) => self.bb.min_x + x,
            Some(Direction::West) => self.bb.max_x - z,
            Some(Direction::East) => self.bb.min_x + z,
            Some(_) => x,
        }
    }
    pub fn world_y(&self, y: i32) -> i32 {
        if self.orientation.is_none() { y } else { y + self.bb.min_y }
    }
    pub fn world_z(&self, x: i32, z: i32) -> i32 {
        match self.orientation {
            None => z,
            Some(Direction::North) => self.bb.max_z - z,
            Some(Direction::South) => self.bb.min_z + z,
            Some(Direction::West) | Some(Direction::East) => self.bb.min_z + x,
            Some(_) => z,
        }
    }
    pub fn world_pos(&self, x: i32, y: i32, z: i32) -> BlockPos {
        BlockPos::new(self.world_x(x, z), self.world_y(y), self.world_z(x, z))
    }
}

/// `SHAPE_CHECK_BLOCKS`: placing these marks the position for post-processing.
fn shape_check(b: Block) -> bool {
    static SET: OnceLock<Vec<Block>> = OnceLock::new();
    SET.get_or_init(|| {
        [
            "nether_brick_fence",
            "torch",
            "wall_torch",
            "oak_fence",
            "spruce_fence",
            "dark_oak_fence",
            "pale_oak_fence",
            "acacia_fence",
            "birch_fence",
            "jungle_fence",
            "ladder",
            "iron_bars",
        ]
        .iter()
        .map(|n| blk(n))
        .collect()
    })
    .contains(&b)
}

/// Blocks a mineshaft piece refuses to overwrite (`MineShaftPiece.canBeReplaced`).
pub type ReplaceGuard<'a> = Option<&'a dyn Fn(BlockState) -> bool>;

/// Placement helpers of vanilla `StructurePiece`, bound to a frame and the target level.
pub struct Placer<'a, 'l> {
    pub f: Frame,
    pub level: &'l mut dyn StructureLevel,
    pub chunk_bb: BoundingBox,
    /// `false` = the block at the target may not be replaced (mineshaft override).
    pub guard: ReplaceGuard<'a>,
}

impl<'a, 'l> Placer<'a, 'l> {
    pub fn new(f: Frame, level: &'l mut dyn StructureLevel, chunk_bb: BoundingBox) -> Self {
        Placer { f, level, chunk_bb, guard: None }
    }
    pub fn world_pos(&self, x: i32, y: i32, z: i32) -> BlockPos {
        self.f.world_pos(x, y, z)
    }
    fn can_be_replaced(&self, x: i32, y: i32, z: i32) -> bool {
        match self.guard {
            None => true,
            Some(g) => {
                let s = self.get_block(x, y, z);
                g(s)
            }
        }
    }
    /// vanilla: `StructurePiece.placeBlock`.
    pub fn place_block(&mut self, mut s: BlockState, x: i32, y: i32, z: i32) {
        let pos = self.world_pos(x, y, z);
        if !self.chunk_bb.is_inside_pos(pos) || !self.can_be_replaced(x, y, z) {
            return;
        }
        if self.f.mirror != Mirror::None {
            s = block::mirror(s, self.f.mirror);
        }
        if self.f.rotation != Rotation::None {
            s = block::rotate(s, self.f.rotation);
        }
        self.level.set_block(pos, s, 2);
        let now = self.level.block_state(pos);
        schedule_fluid_tick(self.level, pos, now);
        if shape_check(s.block()) {
            self.level.mark_shape_check(pos);
        }
    }
    /// vanilla: `StructurePiece.getBlock`.
    pub fn get_block(&self, x: i32, y: i32, z: i32) -> BlockState {
        let p = self.world_pos(x, y, z);
        if !self.chunk_bb.is_inside_pos(p) {
            return BlockState::AIR;
        }
        self.level.block_state(p)
    }
    /// vanilla: `StructurePiece.isInterior`.
    pub fn is_interior(&mut self, x: i32, y: i32, z: i32) -> bool {
        let p = self.world_pos(x, y + 1, z);
        self.chunk_bb.is_inside_pos(p) && p.y < self.level.height_at(Heightmap::OceanFloorWg, p.x, p.z)
    }
    /// vanilla: `StructurePiece.generateAirBox`.
    pub fn generate_air_box(&mut self, x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32) {
        for y in y0..=y1 {
            for x in x0..=x1 {
                for z in z0..=z1 {
                    self.place_block(BlockState::AIR, x, y, z);
                }
            }
        }
    }
    /// vanilla: `StructurePiece.generateBox` (edge + fill states).
    #[allow(clippy::too_many_arguments)]
    pub fn generate_box(
        &mut self,
        x0: i32,
        y0: i32,
        z0: i32,
        x1: i32,
        y1: i32,
        z1: i32,
        edge: BlockState,
        fill: BlockState,
        skip_air: bool,
    ) {
        for y in y0..=y1 {
            for x in x0..=x1 {
                for z in z0..=z1 {
                    if skip_air && self.get_block(x, y, z).is_air() {
                        continue;
                    }
                    if y == y0 || y == y1 || x == x0 || x == x1 || z == z0 || z == z1 {
                        self.place_block(edge, x, y, z);
                    } else {
                        self.place_block(fill, x, y, z);
                    }
                }
            }
        }
    }
    pub fn generate_box_bb(&mut self, b: BoundingBox, edge: BlockState, fill: BlockState, skip_air: bool) {
        self.generate_box(b.min_x, b.min_y, b.min_z, b.max_x, b.max_y, b.max_z, edge, fill, skip_air);
    }
    /// vanilla: `StructurePiece.generateBox` with a `BlockSelector`.
    #[allow(clippy::too_many_arguments)]
    pub fn generate_box_selector(
        &mut self,
        x0: i32,
        y0: i32,
        z0: i32,
        x1: i32,
        y1: i32,
        z1: i32,
        skip_air: bool,
        random: &mut dyn Rng,
        sel: &mut dyn BlockSelector,
    ) {
        for y in y0..=y1 {
            for x in x0..=x1 {
                for z in z0..=z1 {
                    if skip_air && self.get_block(x, y, z).is_air() {
                        continue;
                    }
                    let edge = y == y0 || y == y1 || x == x0 || x == x1 || z == z0 || z == z1;
                    let s = sel.next(random, x, y, z, edge);
                    self.place_block(s, x, y, z);
                }
            }
        }
    }
    /// vanilla: `StructurePiece.generateMaybeBox`.
    #[allow(clippy::too_many_arguments)]
    pub fn generate_maybe_box(
        &mut self,
        random: &mut dyn Rng,
        probability: f32,
        x0: i32,
        y0: i32,
        z0: i32,
        x1: i32,
        y1: i32,
        z1: i32,
        edge: BlockState,
        fill: BlockState,
        skip_air: bool,
        has_to_be_inside: bool,
    ) {
        for y in y0..=y1 {
            for x in x0..=x1 {
                for z in z0..=z1 {
                    if random.next_float() <= probability
                        && (!skip_air || !self.get_block(x, y, z).is_air())
                        && (!has_to_be_inside || self.is_interior(x, y, z))
                    {
                        if y == y0 || y == y1 || x == x0 || x == x1 || z == z0 || z == z1 {
                            self.place_block(edge, x, y, z);
                        } else {
                            self.place_block(fill, x, y, z);
                        }
                    }
                }
            }
        }
    }
    /// vanilla: `StructurePiece.maybeGenerateBlock`.
    pub fn maybe_generate_block(&mut self, random: &mut dyn Rng, probability: f32, x: i32, y: i32, z: i32, s: BlockState) {
        if random.next_float() < probability {
            self.place_block(s, x, y, z);
        }
    }
    /// vanilla: `StructurePiece.generateUpperHalfSphere`.
    #[allow(clippy::too_many_arguments)]
    pub fn generate_upper_half_sphere(&mut self, x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32, fill: BlockState, skip_air: bool) {
        let diag_x = (x1 - x0 + 1) as f32;
        let diag_y = (y1 - y0 + 1) as f32;
        let diag_z = (z1 - z0 + 1) as f32;
        let cx = x0 as f32 + diag_x / 2.0;
        let cz = z0 as f32 + diag_z / 2.0;
        for y in y0..=y1 {
            let ny = (y - y0) as f32 / diag_y;
            for x in x0..=x1 {
                let nx = (x as f32 - cx) / (diag_x * 0.5);
                for z in z0..=z1 {
                    let nz = (z as f32 - cz) / (diag_z * 0.5);
                    if skip_air && self.get_block(x, y, z).is_air() {
                        continue;
                    }
                    let dist = nx * nx + ny * ny + nz * nz;
                    if dist <= 1.05 {
                        self.place_block(fill, x, y, z);
                    }
                }
            }
        }
    }
    /// vanilla: `StructurePiece.fillColumnDown`.
    pub fn fill_column_down(&mut self, s: BlockState, x: i32, start_y: i32, z: i32) {
        let mut p = self.world_pos(x, start_y, z);
        if !self.chunk_bb.is_inside_pos(p) {
            return;
        }
        while is_replaceable_by_structures(self.level.block_state(p)) && p.y > self.level.min_y() + 1 {
            self.level.set_block(p, s, 2);
            p = p.below();
        }
    }
    /// vanilla: `StructurePiece.createChest(level, chunkBB, random, x, y, z, lootTable)`.
    pub fn create_chest(&mut self, random: &mut dyn Rng, x: i32, y: i32, z: i32, loot: &str) -> bool {
        let p = self.world_pos(x, y, z);
        create_chest_at(self.level, self.chunk_bb, random, p, loot, None)
    }
    /// vanilla: `StructurePiece.createDispenser`.
    pub fn create_dispenser(&mut self, random: &mut dyn Rng, x: i32, y: i32, z: i32, facing: Direction, loot: &str) -> bool {
        let p = self.world_pos(x, y, z);
        if self.chunk_bb.is_inside_pos(p) && !block::is(self.level.block_state(p), "minecraft:dispenser") {
            let s = block::with_dir(block::default_state("minecraft:dispenser"), "facing", facing);
            self.place_block(s, x, y, z);
            if self.level.block_entity(p).is_some() {
                let seed = random.next_long();
                set_loot_table(self.level, p, loot, seed);
            }
            return true;
        }
        false
    }
}

/// vanilla: `BlockSelector`.
pub trait BlockSelector {
    fn next(&mut self, random: &mut dyn Rng, x: i32, y: i32, z: i32, is_edge: bool) -> BlockState;
}

/// After `setBlock`: `if (!fluidState.isEmpty()) level.scheduleTick(pos, fluid, 0)`.
pub fn schedule_fluid_tick(level: &mut dyn StructureLevel, pos: BlockPos, s: BlockState) {
    let f = s.fluid();
    if !f.is_empty() {
        level.schedule_tick(ScheduledTick { pos, kind: f.kind.to_string(), delay: 0 });
    }
}

/// vanilla: `StructurePiece.isReplaceableByStructures`.
pub fn is_replaceable_by_structures(s: BlockState) -> bool {
    s.is_air()
        || block::liquid(s)
        || block::is(s, "minecraft:glow_lichen")
        || block::is(s, "minecraft:seagrass")
        || block::is(s, "minecraft:tall_seagrass")
}

/// vanilla: `RandomizableContainer.setBlockEntityLootTable` / `setLootTable(key, seed)` on the
/// block entity at `p` (if present).
pub fn set_loot_table(level: &mut dyn StructureLevel, p: BlockPos, loot: &str, seed: i64) {
    if let Some(be) = level.block_entity(p) {
        be.insert("LootTable".into(), mc_nbt::Tag::String(loot.to_string()));
        if seed != 0 {
            be.insert("LootTableSeed".into(), mc_nbt::Tag::Long(seed));
        } else {
            be.shift_remove("LootTableSeed");
        }
    }
}

/// vanilla: `StructurePiece.reorient`.
pub fn reorient(level: &dyn StructureLevel, p: BlockPos, s: BlockState) -> BlockState {
    let mut solid: Option<Direction> = None;
    for d in Direction::HORIZONTAL {
        let n = level.block_state(p.relative(d));
        if block::is(n, "minecraft:chest") {
            return s;
        }
        if block::solid_render(n) {
            if solid.is_none() {
                solid = Some(d);
            } else {
                solid = None;
                break;
            }
        }
    }
    if let Some(d) = solid {
        return block::with_dir(s, "facing", d.opposite());
    }
    let mut lock = block::get_dir(s, "facing").unwrap_or(Direction::North);
    let mut rel = p.relative(lock);
    if block::solid_render(level.block_state(rel)) {
        lock = lock.opposite();
        rel = p.relative(lock);
    }
    if block::solid_render(level.block_state(rel)) {
        lock = lock.clockwise();
        rel = p.relative(lock);
    }
    if block::solid_render(level.block_state(rel)) {
        lock = lock.opposite();
    }
    block::with_dir(s, "facing", lock)
}

/// vanilla: `StructurePiece.createChest(ServerLevelAccessor, chunkBB, random, pos, lootTable, state)`.
pub fn create_chest_at(
    level: &mut dyn StructureLevel,
    chunk_bb: BoundingBox,
    random: &mut dyn Rng,
    p: BlockPos,
    loot: &str,
    state: Option<BlockState>,
) -> bool {
    if !chunk_bb.is_inside_pos(p) || block::is(level.block_state(p), "minecraft:chest") {
        return false;
    }
    let s = match state {
        Some(s) => s,
        None => reorient(level, p, block::default_state("minecraft:chest")),
    };
    level.set_block(p, s, 2);
    if level.block_entity(p).is_some() {
        let seed = random.next_long();
        set_loot_table(level, p, loot, seed);
    }
    true
}

/// vanilla: `StructurePiece.makeBoundingBox`.
pub fn make_bounding_box(x: i32, y: i32, z: i32, d: Direction, width: i32, height: i32, depth: i32) -> BoundingBox {
    if d.axis() == super::geom::Axis::Z {
        BoundingBox::new(x, y, z, x + width - 1, y + height - 1, z + depth - 1)
    } else {
        BoundingBox::new(x, y, z, x + depth - 1, y + height - 1, z + width - 1)
    }
}

/// vanilla: `StructurePiece.findCollisionPiece`.
pub fn find_collision<'p, T>(pieces: &'p [T], bb: &BoundingBox, get_bb: impl Fn(&T) -> &BoundingBox) -> Option<&'p T> {
    pieces.iter().find(|p| get_bb(p).intersects(bb))
}

/// One structure piece: common vanilla `StructurePiece` state plus per-type data.
#[derive(Clone, Debug)]
pub struct StructurePiece {
    pub ty: PieceType,
    pub frame: Frame,
    pub gen_depth: i32,
    pub data: PieceData,
}

/// Per-type piece fields (vanilla subclasses of `StructurePiece`).
#[derive(Clone, Debug)]
pub enum PieceData {
    Jigsaw(Box<super::jigsaw::PoolPiece>),
    Template(Box<super::template::TemplatePiece>),
    Stronghold(super::structures::stronghold::Data),
    Fortress(super::structures::fortress::Data),
    Mineshaft(super::structures::mineshaft::Data),
    Monument(Box<super::structures::monument::Data>),
    Scattered(super::structures::scattered::Data),
    BuriedTreasure,
}

impl StructurePiece {
    pub fn bb(&self) -> &BoundingBox {
        &self.frame.bb
    }
    /// vanilla: `StructurePiece.move` (+ `PoolElementStructurePiece` / `TemplateStructurePiece`
    /// position updates).
    pub fn move_by(&mut self, dx: i32, dy: i32, dz: i32) {
        self.frame.bb.move_by(dx, dy, dz);
        match &mut self.data {
            PieceData::Jigsaw(p) => p.position = p.position.offset(dx, dy, dz),
            PieceData::Template(t) => t.template_position = t.template_position.offset(dx, dy, dz),
            PieceData::Mineshaft(super::structures::mineshaft::Data::Room { entrances, .. }) => {
                for e in entrances {
                    e.move_by(dx, dy, dz);
                }
            }
            _ => {}
        }
    }
    /// vanilla: `StructurePiece.isCloseToChunk`.
    pub fn is_close_to_chunk(&self, cx: i32, cz: i32, distance: i32) -> bool {
        let (x, z) = (cx << 4, cz << 4);
        self.frame.bb.intersects_xz(x - distance, z - distance, x + 15 + distance, z + 15 + distance)
    }
    /// vanilla: `StructurePiece.getRotation` (pool and template pieces override it).
    pub fn rotation(&self) -> Rotation {
        match &self.data {
            PieceData::Jigsaw(p) => p.rotation,
            PieceData::Template(t) => t.settings.rotation,
            _ => self.frame.rotation,
        }
    }
}

/// vanilla: `StructurePiece.createBoundingBox(pieces)`.
pub fn pieces_bounding_box(pieces: &[StructurePiece]) -> Option<BoundingBox> {
    BoundingBox::encapsulating_boxes(pieces.iter().map(|p| &p.frame.bb))
}
