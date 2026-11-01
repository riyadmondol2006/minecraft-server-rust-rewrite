//! vanilla: `StrongholdStructure` + `StrongholdPieces`.

use mc_data::BlockState;
use mc_nbt::Compound;

use crate::structure::block::{default_state, with, with_dir};
use crate::structure::geom::{BlockPos, BoundingBox, Direction};
use crate::structure::level::StructureLevel;
use crate::structure::nbt::put;
use crate::structure::piece::{BlockSelector, Frame, PieceData, PieceType, Placer, StructurePiece, make_bounding_box};
use crate::structure::rand::{Rng, WorldgenRandom};
use crate::structure::structures::mineshaft::{move_below_sea_level, set_spawner_entity};
use crate::structure::{GenCtx, GenerationStub, StubPieces};

/// vanilla: `StrongholdPiece.SmallDoorType` (saved by enum name).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Door {
    Opening,
    WoodDoor,
    Grates,
    IronDoor,
}

impl Door {
    pub fn name(self) -> &'static str {
        match self {
            Door::Opening => "OPENING",
            Door::WoodDoor => "WOOD_DOOR",
            Door::Grates => "GRATES",
            Door::IronDoor => "IRON_DOOR",
        }
    }
    pub fn parse(s: &str) -> Option<Door> {
        Some(match s {
            "OPENING" => Door::Opening,
            "WOOD_DOOR" => Door::WoodDoor,
            "GRATES" => Door::Grates,
            "IRON_DOOR" => Door::IronDoor,
            _ => return None,
        })
    }
    /// vanilla: `StrongholdPiece.randomSmallDoor`.
    fn random(r: &mut dyn Rng) -> Door {
        match r.next_int_bound(5) {
            2 => Door::WoodDoor,
            3 => Door::Grates,
            4 => Door::IronDoor,
            _ => Door::Opening,
        }
    }
}

/// Per-piece fields of the stronghold piece classes.
#[derive(Clone, Debug)]
pub enum Kind {
    FillerCorridor {
        steps: i32,
    },
    /// `StairsDown`; the start piece is a source `StairsDown`.
    StairsDown {
        is_source: bool,
    },
    Straight {
        left: bool,
        right: bool,
    },
    ChestCorridor {
        has_placed_chest: bool,
    },
    StraightStairsDown,
    LeftTurn,
    RightTurn,
    RoomCrossing {
        ty: i32,
    },
    PrisonHall,
    Library {
        is_tall: bool,
    },
    FiveCrossing {
        left_low: bool,
        left_high: bool,
        right_low: bool,
        right_high: bool,
    },
    PortalRoom {
        has_placed_spawner: bool,
    },
}

#[derive(Clone, Debug)]
pub struct Data {
    pub entry_door: Door,
    pub kind: Kind,
}

/// The weighted piece classes (`STRONGHOLD_PIECE_WEIGHTS`, in order).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Straight,
    PrisonHall,
    LeftTurn,
    RightTurn,
    RoomCrossing,
    StraightStairsDown,
    StairsDown,
    FiveCrossing,
    ChestCorridor,
    Library,
    PortalRoom,
}

const WEIGHTS: [(Class, i32, i32); 11] = [
    (Class::Straight, 40, 0),
    (Class::PrisonHall, 5, 5),
    (Class::LeftTurn, 20, 0),
    (Class::RightTurn, 20, 0),
    (Class::RoomCrossing, 10, 6),
    (Class::StraightStairsDown, 5, 5),
    (Class::StairsDown, 5, 5),
    (Class::FiveCrossing, 5, 4),
    (Class::ChestCorridor, 5, 4),
    (Class::Library, 10, 2),
    (Class::PortalRoom, 20, 1),
];

/// The static generation state of vanilla `StrongholdPieces` plus the start piece's
/// `previousPiece` / `portalRoomPiece` / `pendingChildren`.
struct Gen {
    pieces: Vec<StructurePiece>,
    pending: Vec<usize>,
    current: Vec<usize>,
    place_count: [i32; 11],
    imposed: Option<Class>,
    total_weight: i32,
    previous: Option<usize>,
    portal_room: Option<usize>,
}

fn piece(ty: PieceType, gen_depth: i32, bb: BoundingBox, d: Direction, entry_door: Door, kind: Kind) -> StructurePiece {
    StructurePiece { ty, frame: Frame::new(bb, Some(d)), gen_depth, data: PieceData::Stronghold(Data { entry_door, kind }) }
}

fn data(p: &StructurePiece) -> &Data {
    match &p.data {
        PieceData::Stronghold(d) => d,
        _ => unreachable!("not a stronghold piece"),
    }
}

/// vanilla: `StrongholdPiece.isOkBox`.
fn ok_box(b: &BoundingBox) -> bool {
    b.min_y > 10
}

impl Gen {
    fn new() -> Gen {
        Gen {
            pieces: Vec::new(),
            pending: Vec::new(),
            current: (0..WEIGHTS.len()).collect(),
            place_count: [0; 11],
            imposed: None,
            total_weight: 0,
            previous: None,
            portal_room: None,
        }
    }

    fn collides(&self, b: &BoundingBox) -> bool {
        self.pieces.iter().any(|p| p.frame.bb.intersects(b))
    }

    /// vanilla: `PieceWeight.doPlace` (+ the Library / PortalRoom depth overrides).
    fn do_place(&self, w: usize, depth: i32) -> bool {
        let (class, _, max) = WEIGHTS[w];
        let ok = max == 0 || self.place_count[w] < max;
        match class {
            Class::Library => ok && depth > 4,
            Class::PortalRoom => ok && depth > 5,
            _ => ok,
        }
    }

    /// vanilla: `updatePieceWeight`.
    fn update_piece_weight(&mut self) -> bool {
        let mut any = false;
        self.total_weight = 0;
        for &w in &self.current {
            let (_, weight, max) = WEIGHTS[w];
            if max > 0 && self.place_count[w] < max {
                any = true;
            }
            self.total_weight += weight;
        }
        any
    }

    /// vanilla: `findAndCreatePieceFactory` (the `createPiece` methods).
    #[allow(clippy::too_many_arguments)]
    fn create(&self, class: Class, r: &mut dyn Rng, x: i32, y: i32, z: i32, d: Direction, depth: i32) -> Option<StructurePiece> {
        let ob = |ox: i32, oy: i32, oz: i32, w: i32, h: i32, dp: i32| BoundingBox::orient_box(x, y, z, ox, oy, oz, w, h, dp, d);
        let fits = |b: &BoundingBox| ok_box(b) && !self.collides(b);
        Some(match class {
            Class::Straight => {
                let b = ob(-1, -1, 0, 5, 5, 7);
                if !fits(&b) {
                    return None;
                }
                let door = Door::random(r);
                let left = r.next_int_bound(2) == 0;
                let right = r.next_int_bound(2) == 0;
                piece(PieceType::StrongholdStraight, depth, b, d, door, Kind::Straight { left, right })
            }
            Class::PrisonHall => {
                let b = ob(-1, -1, 0, 9, 5, 11);
                if !fits(&b) {
                    return None;
                }
                piece(PieceType::StrongholdPrisonHall, depth, b, d, Door::random(r), Kind::PrisonHall)
            }
            Class::LeftTurn | Class::RightTurn => {
                let b = ob(-1, -1, 0, 5, 5, 5);
                if !fits(&b) {
                    return None;
                }
                let door = Door::random(r);
                if class == Class::LeftTurn {
                    piece(PieceType::StrongholdLeftTurn, depth, b, d, door, Kind::LeftTurn)
                } else {
                    piece(PieceType::StrongholdRightTurn, depth, b, d, door, Kind::RightTurn)
                }
            }
            Class::RoomCrossing => {
                let b = ob(-4, -1, 0, 11, 7, 11);
                if !fits(&b) {
                    return None;
                }
                let door = Door::random(r);
                let ty = r.next_int_bound(5);
                piece(PieceType::StrongholdRoomCrossing, depth, b, d, door, Kind::RoomCrossing { ty })
            }
            Class::StraightStairsDown => {
                let b = ob(-1, -7, 0, 5, 11, 8);
                if !fits(&b) {
                    return None;
                }
                piece(PieceType::StrongholdStraightStairsDown, depth, b, d, Door::random(r), Kind::StraightStairsDown)
            }
            Class::StairsDown => {
                let b = ob(-1, -7, 0, 5, 11, 5);
                if !fits(&b) {
                    return None;
                }
                piece(PieceType::StrongholdStairsDown, depth, b, d, Door::random(r), Kind::StairsDown { is_source: false })
            }
            Class::FiveCrossing => {
                let b = ob(-4, -3, 0, 10, 9, 11);
                if !fits(&b) {
                    return None;
                }
                let door = Door::random(r);
                let left_low = r.next_bool();
                let left_high = r.next_bool();
                let right_low = r.next_bool();
                let right_high = r.next_int_bound(3) > 0;
                piece(
                    PieceType::StrongholdFiveCrossing,
                    depth,
                    b,
                    d,
                    door,
                    Kind::FiveCrossing { left_low, left_high, right_low, right_high },
                )
            }
            Class::ChestCorridor => {
                let b = ob(-1, -1, 0, 5, 5, 7);
                if !fits(&b) {
                    return None;
                }
                piece(PieceType::StrongholdChestCorridor, depth, b, d, Door::random(r), Kind::ChestCorridor { has_placed_chest: false })
            }
            Class::Library => {
                let mut b = ob(-4, -1, 0, 14, 11, 15);
                if !fits(&b) {
                    b = ob(-4, -1, 0, 14, 6, 15);
                    if !fits(&b) {
                        return None;
                    }
                }
                let door = Door::random(r);
                piece(PieceType::StrongholdLibrary, depth, b, d, door, Kind::Library { is_tall: b.y_span() > 6 })
            }
            Class::PortalRoom => {
                let b = ob(-4, -1, 0, 11, 8, 16);
                if !fits(&b) {
                    return None;
                }
                piece(PieceType::StrongholdPortalRoom, depth, b, d, Door::Opening, Kind::PortalRoom { has_placed_spawner: false })
            }
        })
    }

    /// vanilla: `FillerCorridor.findPieceBox`.
    fn filler_box(&self, x: i32, y: i32, z: i32, d: Direction) -> Option<BoundingBox> {
        let b = BoundingBox::orient_box(x, y, z, -1, -1, 0, 5, 5, 4, d);
        let c = self.pieces.iter().find(|p| p.frame.bb.intersects(&b))?;
        if c.frame.bb.min_y != b.min_y {
            return None;
        }
        for depth in (1..=2).rev() {
            if !c.frame.bb.intersects(&BoundingBox::orient_box(x, y, z, -1, -1, 0, 5, 5, depth, d)) {
                return Some(BoundingBox::orient_box(x, y, z, -1, -1, 0, 5, 5, depth + 1, d));
            }
        }
        None
    }

    /// vanilla: `generatePieceFromSmallDoor`.
    #[allow(clippy::too_many_arguments)]
    fn piece_from_small_door(&mut self, r: &mut dyn Rng, x: i32, y: i32, z: i32, d: Direction, depth: i32) -> Option<StructurePiece> {
        if !self.update_piece_weight() {
            return None;
        }
        if let Some(imposed) = self.imposed.take()
            && let Some(p) = self.create(imposed, r, x, y, z, d, depth)
        {
            return Some(p);
        }
        let mut attempts = 0;
        while attempts < 5 {
            attempts += 1;
            let mut selection = r.next_int_bound(self.total_weight);
            for ci in 0..self.current.len() {
                let w = self.current[ci];
                selection -= WEIGHTS[w].1;
                if selection < 0 {
                    if !self.do_place(w, depth) || Some(w) == self.previous {
                        break;
                    }
                    if let Some(p) = self.create(WEIGHTS[w].0, r, x, y, z, d, depth) {
                        self.place_count[w] += 1;
                        self.previous = Some(w);
                        let (_, _, max) = WEIGHTS[w];
                        if !(max == 0 || self.place_count[w] < max) {
                            self.current.remove(ci);
                        }
                        return Some(p);
                    }
                }
            }
        }
        let b = self.filler_box(x, y, z, d)?;
        if b.min_y > 1 {
            let steps = if d.axis() == crate::structure::geom::Axis::Z { b.z_span() } else { b.x_span() };
            return Some(piece(PieceType::StrongholdFillerCorridor, depth, b, d, Door::Opening, Kind::FillerCorridor { steps }));
        }
        None
    }

    /// vanilla: `generateAndAddPiece`.
    #[allow(clippy::too_many_arguments)]
    fn generate_and_add(&mut self, r: &mut dyn Rng, x: i32, y: i32, z: i32, d: Direction, depth: i32) {
        let start = self.pieces[0].frame.bb;
        if depth > 50 || (x - start.min_x).abs() > 112 || (z - start.min_z).abs() > 112 {
            return;
        }
        if let Some(p) = self.piece_from_small_door(r, x, y, z, d, depth + 1) {
            self.pieces.push(p);
            self.pending.push(self.pieces.len() - 1);
        }
    }

    /// vanilla: `generateSmallDoorChildForward`.
    fn child_forward(&mut self, idx: usize, r: &mut dyn Rng, x_off: i32, y_off: i32) {
        let p = &self.pieces[idx];
        let (b, depth) = (p.frame.bb, p.gen_depth);
        match p.frame.orientation {
            Some(Direction::North) => self.generate_and_add(r, b.min_x + x_off, b.min_y + y_off, b.min_z - 1, Direction::North, depth),
            Some(Direction::South) => self.generate_and_add(r, b.min_x + x_off, b.min_y + y_off, b.max_z + 1, Direction::South, depth),
            Some(Direction::West) => self.generate_and_add(r, b.min_x - 1, b.min_y + y_off, b.min_z + x_off, Direction::West, depth),
            Some(Direction::East) => self.generate_and_add(r, b.max_x + 1, b.min_y + y_off, b.min_z + x_off, Direction::East, depth),
            _ => {}
        }
    }

    /// vanilla: `generateSmallDoorChildLeft`.
    fn child_left(&mut self, idx: usize, r: &mut dyn Rng, y_off: i32, z_off: i32) {
        let p = &self.pieces[idx];
        let (b, depth) = (p.frame.bb, p.gen_depth);
        match p.frame.orientation {
            Some(Direction::North) | Some(Direction::South) => {
                self.generate_and_add(r, b.min_x - 1, b.min_y + y_off, b.min_z + z_off, Direction::West, depth)
            }
            Some(Direction::West) | Some(Direction::East) => {
                self.generate_and_add(r, b.min_x + z_off, b.min_y + y_off, b.min_z - 1, Direction::North, depth)
            }
            _ => {}
        }
    }

    /// vanilla: `generateSmallDoorChildRight`.
    fn child_right(&mut self, idx: usize, r: &mut dyn Rng, y_off: i32, z_off: i32) {
        let p = &self.pieces[idx];
        let (b, depth) = (p.frame.bb, p.gen_depth);
        match p.frame.orientation {
            Some(Direction::North) | Some(Direction::South) => {
                self.generate_and_add(r, b.max_x + 1, b.min_y + y_off, b.min_z + z_off, Direction::East, depth)
            }
            Some(Direction::West) | Some(Direction::East) => {
                self.generate_and_add(r, b.min_x + z_off, b.min_y + y_off, b.max_z + 1, Direction::South, depth)
            }
            _ => {}
        }
    }

    /// vanilla: `addChildren` of every piece class.
    fn add_children(&mut self, idx: usize, r: &mut dyn Rng) {
        let orientation = self.pieces[idx].frame.orientation;
        let north_or_east = matches!(orientation, Some(Direction::North) | Some(Direction::East));
        match data(&self.pieces[idx]).kind.clone() {
            Kind::StairsDown { is_source } => {
                if is_source {
                    self.imposed = Some(Class::FiveCrossing);
                }
                self.child_forward(idx, r, 1, 1);
            }
            Kind::Straight { left, right } => {
                self.child_forward(idx, r, 1, 1);
                if left {
                    self.child_left(idx, r, 1, 2);
                }
                if right {
                    self.child_right(idx, r, 1, 2);
                }
            }
            Kind::ChestCorridor { .. } | Kind::StraightStairsDown | Kind::PrisonHall => self.child_forward(idx, r, 1, 1),
            Kind::LeftTurn => {
                if north_or_east {
                    self.child_left(idx, r, 1, 1);
                } else {
                    self.child_right(idx, r, 1, 1);
                }
            }
            Kind::RightTurn => {
                if north_or_east {
                    self.child_right(idx, r, 1, 1);
                } else {
                    self.child_left(idx, r, 1, 1);
                }
            }
            Kind::RoomCrossing { .. } => {
                self.child_forward(idx, r, 4, 1);
                self.child_left(idx, r, 1, 4);
                self.child_right(idx, r, 1, 4);
            }
            Kind::FiveCrossing { left_low, left_high, right_low, right_high } => {
                // vanilla passes these as the y offsets (`zOffA`/`zOffB` are misnamed)
                let (a, b) = if matches!(orientation, Some(Direction::West) | Some(Direction::North)) { (5, 3) } else { (3, 5) };
                self.child_forward(idx, r, 5, 1);
                if left_low {
                    self.child_left(idx, r, a, 1);
                }
                if left_high {
                    self.child_left(idx, r, b, 7);
                }
                if right_low {
                    self.child_right(idx, r, a, 1);
                }
                if right_high {
                    self.child_right(idx, r, b, 7);
                }
            }
            Kind::PortalRoom { .. } => self.portal_room = Some(idx),
            Kind::Library { .. } | Kind::FillerCorridor { .. } => {}
        }
    }
}

/// vanilla: `StrongholdStructure.findGenerationPoint` / `generatePieces`.
pub fn find_generation_point<'s>(ctx: &mut GenCtx<'_>) -> Option<GenerationStub<'s>> {
    let position = BlockPos::new(ctx.chunk.x << 4, 0, ctx.chunk.z << 4);
    Some(GenerationStub {
        position,
        pieces: StubPieces::Deferred(Box::new(|ctx: &mut GenCtx<'_>| {
            let (cx, cz) = (ctx.chunk.x, ctx.chunk.z);
            let (sea, min_y) = (ctx.g.sea_level(), ctx.g.gen_min_y());
            for tries in 0..10_000i64 {
                let r: &mut WorldgenRandom = &mut ctx.random;
                r.set_large_feature_seed(ctx.g.seed.wrapping_add(tries), cx, cz);
                let mut g = Gen::new();
                let d = Direction::random_horizontal(r);
                let bb = make_bounding_box((cx << 4) + 2, 64, (cz << 4) + 2, d, 5, 11, 5);
                g.pieces.push(piece(PieceType::StrongholdStart, 0, bb, d, Door::Opening, Kind::StairsDown { is_source: true }));
                g.add_children(0, r);
                while !g.pending.is_empty() {
                    let i = r.next_int_bound(g.pending.len() as i32) as usize;
                    let idx = g.pending.remove(i);
                    g.add_children(idx, r);
                }
                move_below_sea_level(&mut g.pieces, sea, min_y, r, 10, |ps, dy| {
                    for p in ps {
                        p.move_by(0, dy, 0);
                    }
                });
                if g.portal_room.is_some() {
                    return g.pieces;
                }
            }
            eprintln!("mc-worldgen: stronghold at chunk {cx},{cz}: no layout with a portal room after 10000 tries");
            Vec::new()
        })),
    })
}

/// Piece NBT (`StrongholdPiece.addAdditionalSaveData` and subclasses).
pub fn save(_p: &StructurePiece, d: &Data, c: &mut Compound) {
    put(c, "EntryDoor", d.entry_door.name());
    match &d.kind {
        Kind::FillerCorridor { steps } => put(c, "Steps", *steps),
        Kind::StairsDown { is_source } => put(c, "Source", *is_source),
        Kind::Straight { left, right } => {
            put(c, "Left", *left);
            put(c, "Right", *right);
        }
        Kind::ChestCorridor { has_placed_chest } => put(c, "Chest", *has_placed_chest),
        Kind::RoomCrossing { ty } => put(c, "Type", *ty),
        Kind::Library { is_tall } => put(c, "Tall", *is_tall),
        Kind::FiveCrossing { left_low, left_high, right_low, right_high } => {
            put(c, "leftLow", *left_low);
            put(c, "leftHigh", *left_high);
            put(c, "rightLow", *right_low);
            put(c, "rightHigh", *right_high);
        }
        Kind::PortalRoom { has_placed_spawner } => put(c, "Mob", *has_placed_spawner),
        Kind::StraightStairsDown | Kind::LeftTurn | Kind::RightTurn | Kind::PrisonHall => {}
    }
}

/// Piece from NBT (vanilla tag constructors); `id` is the piece type id without namespace.
pub fn load(id: &str, c: &Compound) -> Option<Data> {
    let b = |k: &str| c.get(k).and_then(|t| t.as_bool()).unwrap_or(false);
    let i = |k: &str| c.get(k).and_then(|t| t.as_i32()).unwrap_or(0);
    let entry_door = c.get("EntryDoor").and_then(|t| t.as_str()).and_then(Door::parse)?;
    let kind = match id {
        "shfc" => Kind::FillerCorridor { steps: i("Steps") },
        "shsd" | "shstart" => Kind::StairsDown { is_source: b("Source") },
        "shs" => Kind::Straight { left: b("Left"), right: b("Right") },
        "shcc" => Kind::ChestCorridor { has_placed_chest: b("Chest") },
        "shssd" => Kind::StraightStairsDown,
        "shlt" => Kind::LeftTurn,
        "shrt" => Kind::RightTurn,
        "shrc" => Kind::RoomCrossing { ty: i("Type") },
        "shph" => Kind::PrisonHall,
        "shli" => Kind::Library { is_tall: b("Tall") },
        "sh5c" => {
            Kind::FiveCrossing { left_low: b("leftLow"), left_high: b("leftHigh"), right_low: b("rightLow"), right_high: b("rightHigh") }
        }
        "shpr" => Kind::PortalRoom { has_placed_spawner: b("Mob") },
        _ => return None,
    };
    Some(Data { entry_door, kind })
}

// ------------------------------------------------------------------------------------- placement

/// vanilla: `StrongholdPieces.SmoothStoneSelector`.
struct SmoothStone;

impl BlockSelector for SmoothStone {
    fn next(&mut self, random: &mut dyn Rng, _x: i32, _y: i32, _z: i32, is_edge: bool) -> BlockState {
        if !is_edge {
            return default_state("minecraft:cave_air");
        }
        let f = random.next_float();
        default_state(if f < 0.2 {
            "minecraft:cracked_stone_bricks"
        } else if f < 0.5 {
            "minecraft:mossy_stone_bricks"
        } else if f < 0.55 {
            "minecraft:infested_stone_bricks"
        } else {
            "minecraft:stone_bricks"
        })
    }
}

fn ds(name: &str) -> BlockState {
    default_state(name)
}

fn bars(dirs: &[&str]) -> BlockState {
    dirs.iter().fold(ds("minecraft:iron_bars"), |s, d| with(s, d, "true"))
}

fn fence(dirs: &[&str]) -> BlockState {
    dirs.iter().fold(ds("minecraft:oak_fence"), |s, d| with(s, d, "true"))
}

fn torch(d: Direction) -> BlockState {
    with_dir(ds("minecraft:wall_torch"), "facing", d)
}

/// vanilla: `StrongholdPiece.generateSmallDoor`.
fn small_door(pl: &mut Placer<'_, '_>, door: Door, x: i32, y: i32, z: i32) {
    let bricks = ds("minecraft:stone_bricks");
    let air = ds("minecraft:cave_air");
    match door {
        Door::Opening => pl.generate_box(x, y, z, x + 3 - 1, y + 3 - 1, z, air, air, false),
        Door::WoodDoor | Door::IronDoor => {
            for (dx, dy) in [(0, 0), (0, 1), (0, 2), (1, 2), (2, 2), (2, 1), (2, 0)] {
                pl.place_block(bricks, x + dx, y + dy, z);
            }
            let name = if door == Door::WoodDoor { "minecraft:oak_door" } else { "minecraft:iron_door" };
            pl.place_block(ds(name), x + 1, y, z);
            pl.place_block(with(ds(name), "half", "upper"), x + 1, y + 1, z);
            if door == Door::IronDoor {
                pl.place_block(with_dir(ds("minecraft:stone_button"), "facing", Direction::North), x + 2, y + 1, z + 1);
                pl.place_block(with_dir(ds("minecraft:stone_button"), "facing", Direction::South), x + 2, y + 1, z - 1);
            }
        }
        Door::Grates => {
            pl.place_block(air, x + 1, y, z);
            pl.place_block(air, x + 1, y + 1, z);
            pl.place_block(bars(&["west"]), x, y, z);
            pl.place_block(bars(&["west"]), x, y + 1, z);
            pl.place_block(bars(&["east", "west"]), x, y + 2, z);
            pl.place_block(bars(&["east", "west"]), x + 1, y + 2, z);
            pl.place_block(bars(&["east", "west"]), x + 2, y + 2, z);
            pl.place_block(bars(&["east"]), x + 2, y + 1, z);
            pl.place_block(bars(&["east"]), x + 2, y, z);
        }
    }
}

/// vanilla: `postProcess` of every stronghold piece class.
pub fn post_process(p: &mut StructurePiece, level: &mut dyn StructureLevel, random: &mut dyn Rng, chunk_bb: BoundingBox) {
    let frame = p.frame;
    let PieceData::Stronghold(d) = &mut p.data else { return };
    let door = d.entry_door;
    let mut pl = Placer::new(frame, level, chunk_bb);
    let mut sel = SmoothStone;
    let air = ds("minecraft:cave_air");
    let bricks = ds("minecraft:stone_bricks");
    let slab = ds("minecraft:smooth_stone_slab");
    let orientation = frame.orientation;
    let north_or_east = matches!(orientation, Some(Direction::North) | Some(Direction::East));
    match &mut d.kind {
        Kind::FillerCorridor { steps } => {
            for i in 0..*steps {
                for x in 0..5 {
                    pl.place_block(bricks, x, 0, i);
                }
                for y in 1..=3 {
                    pl.place_block(bricks, 0, y, i);
                    pl.place_block(air, 1, y, i);
                    pl.place_block(air, 2, y, i);
                    pl.place_block(air, 3, y, i);
                    pl.place_block(bricks, 4, y, i);
                }
                for x in 0..5 {
                    pl.place_block(bricks, x, 4, i);
                }
            }
        }
        Kind::StairsDown { .. } => {
            pl.generate_box_selector(0, 0, 0, 4, 10, 4, true, random, &mut sel);
            small_door(&mut pl, door, 1, 7, 0);
            small_door(&mut pl, Door::Opening, 1, 1, 4);
            for (s, x, y, z) in [
                (bricks, 2, 6, 1),
                (bricks, 1, 5, 1),
                (slab, 1, 6, 1),
                (bricks, 1, 5, 2),
                (bricks, 1, 4, 3),
                (slab, 1, 5, 3),
                (bricks, 2, 4, 3),
                (bricks, 3, 3, 3),
                (slab, 3, 4, 3),
                (bricks, 3, 3, 2),
                (bricks, 3, 2, 1),
                (slab, 3, 3, 1),
                (bricks, 2, 2, 1),
                (bricks, 1, 1, 1),
                (slab, 1, 2, 1),
                (bricks, 1, 1, 2),
                (slab, 1, 1, 3),
            ] {
                pl.place_block(s, x, y, z);
            }
        }
        Kind::Straight { left, right } => {
            pl.generate_box_selector(0, 0, 0, 4, 4, 6, true, random, &mut sel);
            small_door(&mut pl, door, 1, 1, 0);
            small_door(&mut pl, Door::Opening, 1, 1, 6);
            let (east, west) = (torch(Direction::East), torch(Direction::West));
            pl.maybe_generate_block(random, 0.1, 1, 2, 1, east);
            pl.maybe_generate_block(random, 0.1, 3, 2, 1, west);
            pl.maybe_generate_block(random, 0.1, 1, 2, 5, east);
            pl.maybe_generate_block(random, 0.1, 3, 2, 5, west);
            if *left {
                pl.generate_box(0, 1, 2, 0, 3, 4, air, air, false);
            }
            if *right {
                pl.generate_box(4, 1, 2, 4, 3, 4, air, air, false);
            }
        }
        Kind::ChestCorridor { has_placed_chest } => {
            pl.generate_box_selector(0, 0, 0, 4, 4, 6, true, random, &mut sel);
            small_door(&mut pl, door, 1, 1, 0);
            small_door(&mut pl, Door::Opening, 1, 1, 6);
            pl.generate_box(3, 1, 2, 3, 1, 4, bricks, bricks, false);
            let bslab = ds("minecraft:stone_brick_slab");
            pl.place_block(bslab, 3, 1, 1);
            pl.place_block(bslab, 3, 1, 5);
            pl.place_block(bslab, 3, 2, 2);
            pl.place_block(bslab, 3, 2, 4);
            for z in 2..=4 {
                pl.place_block(bslab, 2, 1, z);
            }
            if !*has_placed_chest && chunk_bb.is_inside_pos(frame.world_pos(3, 2, 3)) {
                *has_placed_chest = true;
                pl.create_chest(random, 3, 2, 3, "minecraft:chests/stronghold_corridor");
            }
        }
        Kind::StraightStairsDown => {
            pl.generate_box_selector(0, 0, 0, 4, 10, 7, true, random, &mut sel);
            small_door(&mut pl, door, 1, 7, 0);
            small_door(&mut pl, Door::Opening, 1, 1, 7);
            let stairs = with_dir(ds("minecraft:cobblestone_stairs"), "facing", Direction::South);
            for i in 0..6 {
                for x in 1..=3 {
                    pl.place_block(stairs, x, 6 - i, 1 + i);
                }
                if i < 5 {
                    for x in 1..=3 {
                        pl.place_block(bricks, x, 5 - i, 1 + i);
                    }
                }
            }
        }
        Kind::LeftTurn | Kind::RightTurn => {
            let left = matches!(d.kind, Kind::LeftTurn);
            pl.generate_box_selector(0, 0, 0, 4, 4, 4, true, random, &mut sel);
            small_door(&mut pl, door, 1, 1, 0);
            if left == north_or_east {
                pl.generate_box(0, 1, 1, 0, 3, 3, air, air, false);
            } else {
                pl.generate_box(4, 1, 1, 4, 3, 3, air, air, false);
            }
        }
        Kind::RoomCrossing { ty } => room_crossing(&mut pl, random, &mut sel, door, *ty),
        Kind::PrisonHall => {
            pl.generate_box_selector(0, 0, 0, 8, 4, 10, true, random, &mut sel);
            small_door(&mut pl, door, 1, 1, 0);
            pl.generate_box(1, 1, 10, 3, 3, 10, air, air, false);
            for z in [1, 3, 7, 9] {
                pl.generate_box_selector(4, 1, z, 4, 3, z, false, random, &mut sel);
            }
            for y in 1..=3 {
                pl.place_block(bars(&["north", "south"]), 4, y, 4);
                pl.place_block(bars(&["north", "south", "east"]), 4, y, 5);
                pl.place_block(bars(&["north", "south"]), 4, y, 6);
                pl.place_block(bars(&["west", "east"]), 5, y, 5);
                pl.place_block(bars(&["west", "east"]), 6, y, 5);
                pl.place_block(bars(&["west", "east"]), 7, y, 5);
            }
            pl.place_block(bars(&["north", "south"]), 4, 3, 2);
            pl.place_block(bars(&["north", "south"]), 4, 3, 8);
            let bottom = with_dir(ds("minecraft:iron_door"), "facing", Direction::West);
            let top = with(bottom, "half", "upper");
            pl.place_block(bottom, 4, 1, 2);
            pl.place_block(top, 4, 2, 2);
            pl.place_block(bottom, 4, 1, 8);
            pl.place_block(top, 4, 2, 8);
        }
        Kind::Library { is_tall } => library(&mut pl, random, &mut sel, door, *is_tall),
        Kind::FiveCrossing { left_low, left_high, right_low, right_high } => {
            pl.generate_box_selector(0, 0, 0, 9, 8, 10, true, random, &mut sel);
            small_door(&mut pl, door, 4, 3, 0);
            if *left_low {
                pl.generate_box(0, 3, 1, 0, 5, 3, air, air, false);
            }
            if *right_low {
                pl.generate_box(9, 3, 1, 9, 5, 3, air, air, false);
            }
            if *left_high {
                pl.generate_box(0, 5, 7, 0, 7, 9, air, air, false);
            }
            if *right_high {
                pl.generate_box(9, 5, 7, 9, 7, 9, air, air, false);
            }
            pl.generate_box(5, 1, 10, 7, 3, 10, air, air, false);
            pl.generate_box_selector(1, 2, 1, 8, 2, 6, false, random, &mut sel);
            pl.generate_box_selector(4, 1, 5, 4, 4, 9, false, random, &mut sel);
            pl.generate_box_selector(8, 1, 5, 8, 4, 9, false, random, &mut sel);
            pl.generate_box_selector(1, 4, 7, 3, 4, 9, false, random, &mut sel);
            pl.generate_box_selector(1, 3, 5, 3, 3, 6, false, random, &mut sel);
            pl.generate_box(1, 3, 4, 3, 3, 4, slab, slab, false);
            pl.generate_box(1, 4, 6, 3, 4, 6, slab, slab, false);
            pl.generate_box_selector(5, 1, 7, 7, 1, 8, false, random, &mut sel);
            pl.generate_box(5, 1, 9, 7, 1, 9, slab, slab, false);
            pl.generate_box(5, 2, 7, 7, 2, 7, slab, slab, false);
            pl.generate_box(4, 5, 7, 4, 5, 9, slab, slab, false);
            pl.generate_box(8, 5, 7, 8, 5, 9, slab, slab, false);
            let double = with(slab, "type", "double");
            pl.generate_box(5, 5, 7, 7, 5, 9, double, double, false);
            pl.place_block(torch(Direction::South), 6, 5, 6);
        }
        Kind::PortalRoom { has_placed_spawner } => {
            portal_room(&mut pl, random, &mut sel);
            if !*has_placed_spawner {
                let pos = frame.world_pos(5, 3, 6);
                if chunk_bb.is_inside_pos(pos) {
                    *has_placed_spawner = true;
                    pl.level.set_block(pos, ds("minecraft:spawner"), 2);
                    set_spawner_entity(pl.level, pos, "minecraft:silverfish");
                }
            }
        }
    }
}

fn room_crossing(pl: &mut Placer<'_, '_>, random: &mut dyn Rng, sel: &mut SmoothStone, door: Door, ty: i32) {
    let air = ds("minecraft:cave_air");
    let bricks = ds("minecraft:stone_bricks");
    let slab = ds("minecraft:smooth_stone_slab");
    let cobble = ds("minecraft:cobblestone");
    let planks = ds("minecraft:oak_planks");
    pl.generate_box_selector(0, 0, 0, 10, 6, 10, true, random, sel);
    small_door(pl, door, 4, 1, 0);
    pl.generate_box(4, 1, 10, 6, 3, 10, air, air, false);
    pl.generate_box(0, 1, 4, 0, 3, 6, air, air, false);
    pl.generate_box(10, 1, 4, 10, 3, 6, air, air, false);
    match ty {
        0 => {
            pl.place_block(bricks, 5, 1, 5);
            pl.place_block(bricks, 5, 2, 5);
            pl.place_block(bricks, 5, 3, 5);
            pl.place_block(torch(Direction::West), 4, 3, 5);
            pl.place_block(torch(Direction::East), 6, 3, 5);
            pl.place_block(torch(Direction::South), 5, 3, 4);
            pl.place_block(torch(Direction::North), 5, 3, 6);
            for (x, z) in [(4, 4), (4, 5), (4, 6), (6, 4), (6, 5), (6, 6), (5, 4), (5, 6)] {
                pl.place_block(slab, x, 1, z);
            }
        }
        1 => {
            for i in 0..5 {
                pl.place_block(bricks, 3, 1, 3 + i);
                pl.place_block(bricks, 7, 1, 3 + i);
                pl.place_block(bricks, 3 + i, 1, 3);
                pl.place_block(bricks, 3 + i, 1, 7);
            }
            pl.place_block(bricks, 5, 1, 5);
            pl.place_block(bricks, 5, 2, 5);
            pl.place_block(bricks, 5, 3, 5);
            pl.place_block(ds("minecraft:water"), 5, 4, 5);
        }
        2 => {
            for z in 1..=9 {
                pl.place_block(cobble, 1, 3, z);
                pl.place_block(cobble, 9, 3, z);
            }
            for x in 1..=9 {
                pl.place_block(cobble, x, 3, 1);
                pl.place_block(cobble, x, 3, 9);
            }
            for (x, y, z) in [(5, 1, 4), (5, 1, 6), (5, 3, 4), (5, 3, 6), (4, 1, 5), (6, 1, 5), (4, 3, 5), (6, 3, 5)] {
                pl.place_block(cobble, x, y, z);
            }
            for y in 1..=3 {
                pl.place_block(cobble, 4, y, 4);
                pl.place_block(cobble, 6, y, 4);
                pl.place_block(cobble, 4, y, 6);
                pl.place_block(cobble, 6, y, 6);
            }
            pl.place_block(ds("minecraft:wall_torch"), 5, 3, 5);
            for z in 2..=8 {
                pl.place_block(planks, 2, 3, z);
                pl.place_block(planks, 3, 3, z);
                if z <= 3 || z >= 7 {
                    pl.place_block(planks, 4, 3, z);
                    pl.place_block(planks, 5, 3, z);
                    pl.place_block(planks, 6, 3, z);
                }
                pl.place_block(planks, 7, 3, z);
                pl.place_block(planks, 8, 3, z);
            }
            let ladder = with_dir(ds("minecraft:ladder"), "facing", Direction::West);
            pl.place_block(ladder, 9, 1, 3);
            pl.place_block(ladder, 9, 2, 3);
            pl.place_block(ladder, 9, 3, 3);
            pl.create_chest(random, 3, 4, 8, "minecraft:chests/stronghold_crossing");
        }
        _ => {}
    }
}

fn library(pl: &mut Placer<'_, '_>, random: &mut dyn Rng, sel: &mut SmoothStone, door: Door, tall: bool) {
    let planks = ds("minecraft:oak_planks");
    let shelf = ds("minecraft:bookshelf");
    let cobweb = ds("minecraft:cobweb");
    let height = if tall { 11 } else { 6 };
    pl.generate_box_selector(0, 0, 0, 13, height - 1, 14, true, random, sel);
    small_door(pl, door, 4, 1, 0);
    pl.generate_maybe_box(random, 0.07, 2, 1, 1, 11, 4, 13, cobweb, cobweb, false, false);
    for d in 1..=13 {
        if (d - 1) % 4 == 0 {
            pl.generate_box(1, 1, d, 1, 4, d, planks, planks, false);
            pl.generate_box(12, 1, d, 12, 4, d, planks, planks, false);
            pl.place_block(torch(Direction::East), 2, 3, d);
            pl.place_block(torch(Direction::West), 11, 3, d);
            if tall {
                pl.generate_box(1, 6, d, 1, 9, d, planks, planks, false);
                pl.generate_box(12, 6, d, 12, 9, d, planks, planks, false);
            }
        } else {
            pl.generate_box(1, 1, d, 1, 4, d, shelf, shelf, false);
            pl.generate_box(12, 1, d, 12, 4, d, shelf, shelf, false);
            if tall {
                pl.generate_box(1, 6, d, 1, 9, d, shelf, shelf, false);
                pl.generate_box(12, 6, d, 12, 9, d, shelf, shelf, false);
            }
        }
    }
    for d in (3..12).step_by(2) {
        pl.generate_box(3, 1, d, 4, 3, d, shelf, shelf, false);
        pl.generate_box(6, 1, d, 7, 3, d, shelf, shelf, false);
        pl.generate_box(9, 1, d, 10, 3, d, shelf, shelf, false);
    }
    if tall {
        pl.generate_box(1, 5, 1, 3, 5, 13, planks, planks, false);
        pl.generate_box(10, 5, 1, 12, 5, 13, planks, planks, false);
        pl.generate_box(4, 5, 1, 9, 5, 2, planks, planks, false);
        pl.generate_box(4, 5, 12, 9, 5, 13, planks, planks, false);
        pl.place_block(planks, 9, 5, 11);
        pl.place_block(planks, 8, 5, 11);
        pl.place_block(planks, 9, 5, 10);
        let we = fence(&["west", "east"]);
        let ns = fence(&["north", "south"]);
        pl.generate_box(3, 6, 3, 3, 6, 11, ns, ns, false);
        pl.generate_box(10, 6, 3, 10, 6, 9, ns, ns, false);
        pl.generate_box(4, 6, 2, 9, 6, 2, we, we, false);
        pl.generate_box(4, 6, 12, 7, 6, 12, we, we, false);
        pl.place_block(fence(&["north", "east"]), 3, 6, 2);
        pl.place_block(fence(&["south", "east"]), 3, 6, 12);
        pl.place_block(fence(&["north", "west"]), 10, 6, 2);
        for i in 0..=2 {
            pl.place_block(fence(&["south", "west"]), 8 + i, 6, 12 - i);
            if i != 2 {
                pl.place_block(fence(&["north", "east"]), 8 + i, 6, 11 - i);
            }
        }
        let ladder = with_dir(ds("minecraft:ladder"), "facing", Direction::South);
        for y in 1..=7 {
            pl.place_block(ladder, 10, y, 13);
        }
        let e = fence(&["east"]);
        let w = fence(&["west"]);
        pl.place_block(e, 6, 9, 7);
        pl.place_block(w, 7, 9, 7);
        pl.place_block(e, 6, 8, 7);
        pl.place_block(w, 7, 8, 7);
        let nswe = with(with(ns, "west", "true"), "east", "true");
        pl.place_block(nswe, 6, 7, 7);
        pl.place_block(nswe, 7, 7, 7);
        pl.place_block(e, 5, 7, 7);
        pl.place_block(w, 8, 7, 7);
        pl.place_block(with(e, "north", "true"), 6, 7, 6);
        pl.place_block(with(e, "south", "true"), 6, 7, 8);
        pl.place_block(with(w, "north", "true"), 7, 7, 6);
        pl.place_block(with(w, "south", "true"), 7, 7, 8);
        let t = ds("minecraft:torch");
        for (x, z) in [(5, 7), (8, 7), (6, 6), (6, 8), (7, 6), (7, 8)] {
            pl.place_block(t, x, 8, z);
        }
    }
    pl.create_chest(random, 3, 3, 5, "minecraft:chests/stronghold_library");
    if tall {
        pl.place_block(ds("minecraft:cave_air"), 12, 9, 1);
        pl.create_chest(random, 12, 8, 1, "minecraft:chests/stronghold_library");
    }
}

fn portal_room(pl: &mut Placer<'_, '_>, random: &mut dyn Rng, sel: &mut SmoothStone) {
    let lava = ds("minecraft:lava");
    pl.generate_box_selector(0, 0, 0, 10, 7, 15, false, random, sel);
    small_door(pl, Door::Grates, 4, 1, 0);
    for (x0, y0, z0, x1, y1, z1) in
        [(1, 6, 1, 1, 6, 14), (9, 6, 1, 9, 6, 14), (2, 6, 1, 8, 6, 2), (2, 6, 14, 8, 6, 14), (1, 1, 1, 2, 1, 4), (8, 1, 1, 9, 1, 4)]
    {
        pl.generate_box_selector(x0, y0, z0, x1, y1, z1, false, random, sel);
    }
    pl.generate_box(1, 1, 1, 1, 1, 3, lava, lava, false);
    pl.generate_box(9, 1, 1, 9, 1, 3, lava, lava, false);
    pl.generate_box_selector(3, 1, 8, 7, 1, 12, false, random, sel);
    pl.generate_box(4, 1, 9, 6, 1, 11, lava, lava, false);
    let ns = bars(&["north", "south"]);
    let we = bars(&["west", "east"]);
    for z in (3..14).step_by(2) {
        pl.generate_box(0, 3, z, 0, 4, z, ns, ns, false);
        pl.generate_box(10, 3, z, 10, 4, z, ns, ns, false);
    }
    for x in (2..9).step_by(2) {
        pl.generate_box(x, 3, 15, x, 4, 15, we, we, false);
    }
    let stairs = with_dir(ds("minecraft:stone_brick_stairs"), "facing", Direction::North);
    pl.generate_box_selector(4, 1, 5, 6, 1, 7, false, random, sel);
    pl.generate_box_selector(4, 2, 6, 6, 2, 7, false, random, sel);
    pl.generate_box_selector(4, 3, 7, 6, 3, 7, false, random, sel);
    for x in 4..=6 {
        pl.place_block(stairs, x, 1, 4);
        pl.place_block(stairs, x, 2, 5);
        pl.place_block(stairs, x, 3, 6);
    }
    let frame =
        |d: Direction, eye: bool| with(with_dir(ds("minecraft:end_portal_frame"), "facing", d), "eye", if eye { "true" } else { "false" });
    let mut eyes = [false; 12];
    let mut all = true;
    for e in eyes.iter_mut() {
        *e = random.next_float() > 0.9;
        all &= *e;
    }
    let spots = [
        (Direction::North, 4, 8),
        (Direction::North, 5, 8),
        (Direction::North, 6, 8),
        (Direction::South, 4, 12),
        (Direction::South, 5, 12),
        (Direction::South, 6, 12),
        (Direction::East, 3, 9),
        (Direction::East, 3, 10),
        (Direction::East, 3, 11),
        (Direction::West, 7, 9),
        (Direction::West, 7, 10),
        (Direction::West, 7, 11),
    ];
    for (i, (d, x, z)) in spots.into_iter().enumerate() {
        pl.place_block(frame(d, eyes[i]), x, 3, z);
    }
    if all {
        let portal = ds("minecraft:end_portal");
        for z in 9..=11 {
            for x in 4..=6 {
                pl.place_block(portal, x, 3, z);
            }
        }
    }
}
