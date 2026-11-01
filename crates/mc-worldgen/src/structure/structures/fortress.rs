//! vanilla: `NetherFortressStructure` + `NetherFortressPieces`.

use mc_data::BlockState;
use mc_nbt::Compound;

use crate::structure::block::{default_state, with};
use crate::structure::geom::{BlockPos, BoundingBox, Direction};
use crate::structure::level::StructureLevel;
use crate::structure::nbt::put;
use crate::structure::piece::{Frame, PieceData, PieceType, Placer, StructurePiece, make_bounding_box, schedule_fluid_tick};
use crate::structure::rand::{Rng, legacy};
use crate::structure::structures::mineshaft::set_spawner_entity;
use crate::structure::{GenCtx, GenerationStub, StubPieces};

type P<'a, 'l> = Placer<'a, 'l>;

fn ds(name: &str) -> BlockState {
    default_state(name)
}

/// Per-piece fields of the fortress piece classes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    BridgeStraight,
    BridgeEndFiller { self_seed: i32 },
    BridgeCrossing,
    RoomCrossing,
    StairsRoom,
    MonsterThrone { has_placed_spawner: bool },
    CastleEntrance,
    CastleStalkRoom,
    SmallCorridor,
    SmallCorridorCrossing,
    SmallCorridorRightTurn { is_needing_chest: bool },
    SmallCorridorLeftTurn { is_needing_chest: bool },
    CorridorStairs,
    CorridorTBalcony,
}

pub type Data = Kind;

/// Weighted piece classes (`BRIDGE_PIECE_WEIGHTS` / `CASTLE_PIECE_WEIGHTS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    BridgeStraight,
    BridgeCrossing,
    RoomCrossing,
    StairsRoom,
    MonsterThrone,
    CastleEntrance,
    SmallCorridor,
    SmallCorridorCrossing,
    SmallCorridorRightTurn,
    SmallCorridorLeftTurn,
    CorridorStairs,
    CorridorTBalcony,
    CastleStalkRoom,
}

/// (class, weight, max place count, allow in row); bridge pieces first, castle pieces after.
const WEIGHTS: [(Class, i32, i32, bool); 13] = [
    (Class::BridgeStraight, 30, 0, true),
    (Class::BridgeCrossing, 10, 4, false),
    (Class::RoomCrossing, 10, 4, false),
    (Class::StairsRoom, 10, 3, false),
    (Class::MonsterThrone, 5, 2, false),
    (Class::CastleEntrance, 5, 1, false),
    (Class::SmallCorridor, 25, 0, true),
    (Class::SmallCorridorCrossing, 15, 5, false),
    (Class::SmallCorridorRightTurn, 5, 10, false),
    (Class::SmallCorridorLeftTurn, 5, 10, false),
    (Class::CorridorStairs, 10, 3, true),
    (Class::CorridorTBalcony, 7, 2, false),
    (Class::CastleStalkRoom, 5, 2, false),
];

struct Gen {
    pieces: Vec<StructurePiece>,
    pending: Vec<usize>,
    bridge: Vec<usize>,
    castle: Vec<usize>,
    place_count: [i32; 13],
    previous: Option<usize>,
}

fn piece(ty: PieceType, gen_depth: i32, bb: BoundingBox, d: Direction, kind: Kind) -> StructurePiece {
    StructurePiece { ty, frame: Frame::new(bb, Some(d)), gen_depth, data: PieceData::Fortress(kind) }
}

fn ok_box(b: &BoundingBox) -> bool {
    b.min_y > 10
}

impl Gen {
    fn collides(&self, b: &BoundingBox) -> bool {
        self.pieces.iter().any(|p| p.frame.bb.intersects(b))
    }

    /// vanilla: `BridgeEndFiller.createPiece`.
    fn end_filler(&self, r: &mut dyn Rng, x: i32, y: i32, z: i32, d: Direction, depth: i32) -> Option<StructurePiece> {
        let b = BoundingBox::orient_box(x, y, z, -1, -3, 0, 5, 10, 8, d);
        if !ok_box(&b) || self.collides(&b) {
            return None;
        }
        let self_seed = r.next_int();
        Some(piece(PieceType::NetherFortressBridgeEndFiller, depth, b, d, Kind::BridgeEndFiller { self_seed }))
    }

    /// vanilla: `findAndCreateBridgePieceFactory` (the `createPiece` methods).
    #[allow(clippy::too_many_arguments)]
    fn create(&self, class: Class, r: &mut dyn Rng, x: i32, y: i32, z: i32, d: Direction, depth: i32) -> Option<StructurePiece> {
        use PieceType as T;
        let (ty, off, size, kind) = match class {
            Class::BridgeStraight => (T::NetherFortressBridgeStraight, (-1, -3, 0), (5, 10, 19), Kind::BridgeStraight),
            Class::BridgeCrossing => (T::NetherFortressBridgeCrossing, (-8, -3, 0), (19, 10, 19), Kind::BridgeCrossing),
            Class::RoomCrossing => (T::NetherFortressRoomCrossing, (-2, 0, 0), (7, 9, 7), Kind::RoomCrossing),
            Class::StairsRoom => (T::NetherFortressStairsRoom, (-2, 0, 0), (7, 11, 7), Kind::StairsRoom),
            Class::MonsterThrone => {
                (T::NetherFortressMonsterThrone, (-2, 0, 0), (7, 8, 9), Kind::MonsterThrone { has_placed_spawner: false })
            }
            Class::CastleEntrance => (T::NetherFortressCastleEntrance, (-5, -3, 0), (13, 14, 13), Kind::CastleEntrance),
            Class::SmallCorridor => (T::NetherFortressCastleSmallCorridor, (-1, 0, 0), (5, 7, 5), Kind::SmallCorridor),
            Class::SmallCorridorCrossing => {
                (T::NetherFortressCastleSmallCorridorCrossing, (-1, 0, 0), (5, 7, 5), Kind::SmallCorridorCrossing)
            }
            Class::SmallCorridorRightTurn => (
                T::NetherFortressCastleSmallCorridorRightTurn,
                (-1, 0, 0),
                (5, 7, 5),
                Kind::SmallCorridorRightTurn { is_needing_chest: false },
            ),
            Class::SmallCorridorLeftTurn => (
                T::NetherFortressCastleSmallCorridorLeftTurn,
                (-1, 0, 0),
                (5, 7, 5),
                Kind::SmallCorridorLeftTurn { is_needing_chest: false },
            ),
            Class::CorridorStairs => (T::NetherFortressCastleCorridorStairs, (-1, -7, 0), (5, 14, 10), Kind::CorridorStairs),
            Class::CorridorTBalcony => (T::NetherFortressCastleCorridorTBalcony, (-3, 0, 0), (9, 7, 9), Kind::CorridorTBalcony),
            Class::CastleStalkRoom => (T::NetherFortressCastleStalkRoom, (-5, -3, 0), (13, 14, 13), Kind::CastleStalkRoom),
        };
        let b = BoundingBox::orient_box(x, y, z, off.0, off.1, off.2, size.0, size.1, size.2, d);
        if !ok_box(&b) || self.collides(&b) {
            return None;
        }
        let kind = match kind {
            Kind::SmallCorridorRightTurn { .. } => Kind::SmallCorridorRightTurn { is_needing_chest: r.next_int_bound(3) == 0 },
            Kind::SmallCorridorLeftTurn { .. } => Kind::SmallCorridorLeftTurn { is_needing_chest: r.next_int_bound(3) == 0 },
            k => k,
        };
        Some(piece(ty, depth, b, d, kind))
    }

    /// vanilla: `NetherBridgePiece.generatePiece`.
    #[allow(clippy::too_many_arguments)]
    fn generate_piece(
        &mut self,
        castle: bool,
        r: &mut dyn Rng,
        x: i32,
        y: i32,
        z: i32,
        d: Direction,
        depth: i32,
    ) -> Option<StructurePiece> {
        let list = if castle { &self.castle } else { &self.bridge };
        let mut any = false;
        let mut total = 0;
        for &w in list {
            let (_, weight, max, _) = WEIGHTS[w];
            if max > 0 && self.place_count[w] < max {
                any = true;
            }
            total += weight;
        }
        let total = if any { total } else { -1 };
        let do_stuff = total > 0 && depth <= 30;
        let mut attempts = 0;
        while attempts < 5 && do_stuff {
            attempts += 1;
            let mut selection = r.next_int_bound(total);
            let len = if castle { self.castle.len() } else { self.bridge.len() };
            for ci in 0..len {
                let w = if castle { self.castle[ci] } else { self.bridge[ci] };
                let (class, weight, max, allow_in_row) = WEIGHTS[w];
                selection -= weight;
                if selection < 0 {
                    let can = max == 0 || self.place_count[w] < max;
                    if !can || (Some(w) == self.previous && !allow_in_row) {
                        break;
                    }
                    if let Some(p) = self.create(class, r, x, y, z, d, depth) {
                        self.place_count[w] += 1;
                        self.previous = Some(w);
                        if !(max == 0 || self.place_count[w] < max) {
                            if castle {
                                self.castle.remove(ci);
                            } else {
                                self.bridge.remove(ci);
                            }
                        }
                        return Some(p);
                    }
                }
            }
        }
        self.end_filler(r, x, y, z, d, depth)
    }

    /// vanilla: `generateAndAddPiece` (a filler made for an out-of-range foot is discarded).
    #[allow(clippy::too_many_arguments)]
    fn generate_and_add(&mut self, r: &mut dyn Rng, x: i32, y: i32, z: i32, d: Direction, depth: i32, castle: bool) {
        let start = self.pieces[0].frame.bb;
        if (x - start.min_x).abs() > 112 || (z - start.min_z).abs() > 112 {
            let _ = self.end_filler(r, x, y, z, d, depth);
            return;
        }
        if let Some(p) = self.generate_piece(castle, r, x, y, z, d, depth + 1) {
            self.pieces.push(p);
            self.pending.push(self.pieces.len() - 1);
        }
    }

    fn child_forward(&mut self, idx: usize, r: &mut dyn Rng, x_off: i32, y_off: i32, castle: bool) {
        let p = &self.pieces[idx];
        let (b, depth) = (p.frame.bb, p.gen_depth);
        match p.frame.orientation {
            Some(Direction::North) => {
                self.generate_and_add(r, b.min_x + x_off, b.min_y + y_off, b.min_z - 1, Direction::North, depth, castle)
            }
            Some(Direction::South) => {
                self.generate_and_add(r, b.min_x + x_off, b.min_y + y_off, b.max_z + 1, Direction::South, depth, castle)
            }
            Some(Direction::West) => {
                self.generate_and_add(r, b.min_x - 1, b.min_y + y_off, b.min_z + x_off, Direction::West, depth, castle)
            }
            Some(Direction::East) => {
                self.generate_and_add(r, b.max_x + 1, b.min_y + y_off, b.min_z + x_off, Direction::East, depth, castle)
            }
            _ => {}
        }
    }

    fn child_left(&mut self, idx: usize, r: &mut dyn Rng, y_off: i32, z_off: i32, castle: bool) {
        let p = &self.pieces[idx];
        let (b, depth) = (p.frame.bb, p.gen_depth);
        match p.frame.orientation {
            Some(Direction::North) | Some(Direction::South) => {
                self.generate_and_add(r, b.min_x - 1, b.min_y + y_off, b.min_z + z_off, Direction::West, depth, castle)
            }
            Some(Direction::West) | Some(Direction::East) => {
                self.generate_and_add(r, b.min_x + z_off, b.min_y + y_off, b.min_z - 1, Direction::North, depth, castle)
            }
            _ => {}
        }
    }

    fn child_right(&mut self, idx: usize, r: &mut dyn Rng, y_off: i32, z_off: i32, castle: bool) {
        let p = &self.pieces[idx];
        let (b, depth) = (p.frame.bb, p.gen_depth);
        match p.frame.orientation {
            Some(Direction::North) | Some(Direction::South) => {
                self.generate_and_add(r, b.max_x + 1, b.min_y + y_off, b.min_z + z_off, Direction::East, depth, castle)
            }
            Some(Direction::West) | Some(Direction::East) => {
                self.generate_and_add(r, b.min_x + z_off, b.min_y + y_off, b.max_z + 1, Direction::South, depth, castle)
            }
            _ => {}
        }
    }

    /// vanilla: `addChildren` of every piece class.
    fn add_children(&mut self, idx: usize, r: &mut dyn Rng) {
        let orientation = self.pieces[idx].frame.orientation;
        let PieceData::Fortress(kind) = &self.pieces[idx].data else { return };
        match kind.clone() {
            Kind::BridgeStraight => self.child_forward(idx, r, 1, 3, false),
            Kind::BridgeCrossing => {
                self.child_forward(idx, r, 8, 3, false);
                self.child_left(idx, r, 3, 8, false);
                self.child_right(idx, r, 3, 8, false);
            }
            Kind::RoomCrossing => {
                self.child_forward(idx, r, 2, 0, false);
                self.child_left(idx, r, 0, 2, false);
                self.child_right(idx, r, 0, 2, false);
            }
            Kind::StairsRoom => self.child_right(idx, r, 6, 2, false),
            Kind::CastleEntrance => self.child_forward(idx, r, 5, 3, true),
            Kind::CastleStalkRoom => {
                self.child_forward(idx, r, 5, 3, true);
                self.child_forward(idx, r, 5, 11, true);
            }
            Kind::SmallCorridor | Kind::CorridorStairs => self.child_forward(idx, r, 1, 0, true),
            Kind::SmallCorridorCrossing => {
                self.child_forward(idx, r, 1, 0, true);
                self.child_left(idx, r, 0, 1, true);
                self.child_right(idx, r, 0, 1, true);
            }
            Kind::SmallCorridorRightTurn { .. } => self.child_right(idx, r, 0, 1, true),
            Kind::SmallCorridorLeftTurn { .. } => self.child_left(idx, r, 0, 1, true),
            Kind::CorridorTBalcony => {
                let z_off = if matches!(orientation, Some(Direction::West) | Some(Direction::North)) { 5 } else { 1 };
                let castle = r.next_int_bound(8) > 0;
                self.child_left(idx, r, 0, z_off, castle);
                let castle = r.next_int_bound(8) > 0;
                self.child_right(idx, r, 0, z_off, castle);
            }
            Kind::MonsterThrone { .. } | Kind::BridgeEndFiller { .. } => {}
        }
    }
}

/// vanilla: `NetherFortressStructure.findGenerationPoint` / `generatePieces`.
pub fn find_generation_point<'s>(ctx: &mut GenCtx<'_>) -> Option<GenerationStub<'s>> {
    let position = BlockPos::new(ctx.chunk.x << 4, 64, ctx.chunk.z << 4);
    Some(GenerationStub {
        position,
        pieces: StubPieces::Deferred(Box::new(|ctx: &mut GenCtx<'_>| {
            let r = &mut ctx.random;
            let d = Direction::random_horizontal(r);
            let bb = make_bounding_box((ctx.chunk.x << 4) + 2, 64, (ctx.chunk.z << 4) + 2, d, 19, 10, 19);
            let mut g = Gen {
                pieces: Vec::new(),
                pending: Vec::new(),
                bridge: (0..6).collect(),
                castle: (6..13).collect(),
                place_count: [0; 13],
                previous: None,
            };
            // the start piece is a bridge crossing (saved with that id)
            g.pieces.push(piece(PieceType::NetherFortressBridgeCrossing, 0, bb, d, Kind::BridgeCrossing));
            g.add_children(0, r);
            while !g.pending.is_empty() {
                let i = r.next_int_bound(g.pending.len() as i32) as usize;
                let idx = g.pending.remove(i);
                g.add_children(idx, r);
            }
            // vanilla: StructurePiecesBuilder.moveInsideHeights(random, 48, 70)
            let all = crate::structure::piece::pieces_bounding_box(&g.pieces).expect("fortress pieces");
            let span = 70 - 48 + 1 - all.y_span();
            let y0 = if span > 1 { 48 + r.next_int_bound(span) } else { 48 };
            let dy = y0 - all.min_y;
            for p in &mut g.pieces {
                p.move_by(0, dy, 0);
            }
            g.pieces
        })),
    })
}

/// Piece NBT (`NetherBridgePiece.addAdditionalSaveData` and subclasses).
pub fn save(_p: &StructurePiece, d: &Data, c: &mut Compound) {
    match d {
        Kind::BridgeEndFiller { self_seed } => put(c, "Seed", *self_seed),
        Kind::MonsterThrone { has_placed_spawner } => put(c, "Mob", *has_placed_spawner),
        Kind::SmallCorridorRightTurn { is_needing_chest } | Kind::SmallCorridorLeftTurn { is_needing_chest } => {
            put(c, "Chest", *is_needing_chest)
        }
        _ => {}
    }
}

/// Piece from NBT; `id` without namespace.
pub fn load(id: &str, c: &Compound) -> Option<Data> {
    let b = |k: &str| c.get(k).and_then(|t| t.as_bool()).unwrap_or(false);
    Some(match id {
        "nebs" => Kind::BridgeStraight,
        "nebef" => Kind::BridgeEndFiller { self_seed: c.get("Seed").and_then(|t| t.as_i32()).unwrap_or(0) },
        "nebcr" | "nestart" => Kind::BridgeCrossing,
        "nerc" => Kind::RoomCrossing,
        "nesr" => Kind::StairsRoom,
        "nemt" => Kind::MonsterThrone { has_placed_spawner: b("Mob") },
        "nece" => Kind::CastleEntrance,
        "necsr" => Kind::CastleStalkRoom,
        "nesc" => Kind::SmallCorridor,
        "nescsc" => Kind::SmallCorridorCrossing,
        "nescrt" => Kind::SmallCorridorRightTurn { is_needing_chest: b("Chest") },
        "nesclt" => Kind::SmallCorridorLeftTurn { is_needing_chest: b("Chest") },
        "neccs" => Kind::CorridorStairs,
        "nectb" => Kind::CorridorTBalcony,
        _ => return None,
    })
}

/// vanilla: `postProcess` of every fortress piece class.
pub fn post_process(p: &mut StructurePiece, level: &mut dyn StructureLevel, random: &mut dyn Rng, chunk_bb: BoundingBox) {
    let frame = p.frame;
    let PieceData::Fortress(d) = &mut p.data else { return };
    let mut placer = Placer::new(frame, level, chunk_bb);
    let pl = &mut placer;
    match d {
        Kind::BridgeStraight => bridge_straight(pl, d, random),
        Kind::BridgeEndFiller { .. } => bridge_end_filler(pl, d, random),
        Kind::BridgeCrossing => bridge_crossing(pl, d, random),
        Kind::RoomCrossing => room_crossing(pl, d, random),
        Kind::StairsRoom => stairs_room(pl, d, random),
        Kind::MonsterThrone { .. } => monster_throne(pl, d, random),
        Kind::CastleEntrance => castle_entrance(pl, d, random),
        Kind::CastleStalkRoom => castle_stalk_room(pl, d, random),
        Kind::SmallCorridor => small_corridor(pl, d, random),
        Kind::SmallCorridorCrossing => small_corridor_crossing(pl, d, random),
        Kind::SmallCorridorRightTurn { .. } => small_corridor_right_turn(pl, d, random),
        Kind::SmallCorridorLeftTurn { .. } => small_corridor_left_turn(pl, d, random),
        Kind::CorridorStairs => corridor_stairs(pl, d, random),
        Kind::CorridorTBalcony => corridor_t_balcony(pl, d, random),
    }
}

// ----------------------------------------------------- drawing code (mechanically ported bodies)

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn bridge_straight(pl: &mut P<'_, '_>, d: &mut Kind, random: &mut dyn Rng) {
    pl.generate_box(0, 3, 0, 4, 4, 18, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(1, 5, 0, 3, 7, 18, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.generate_box(0, 5, 0, 0, 5, 18, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(4, 5, 0, 4, 5, 18, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 2, 0, 4, 2, 5, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 2, 13, 4, 2, 18, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 0, 0, 4, 1, 3, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 0, 15, 4, 1, 18, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    for x in 0..=4 {
        for z in 0..=2 {
            pl.fill_column_down(ds("minecraft:nether_bricks"), x, -1, z);
            pl.fill_column_down(ds("minecraft:nether_bricks"), x, -1, 18 - z);
        }
    }
    let mut nsFence = with((with(ds("minecraft:nether_brick_fence"), "north", "true")), "south", "true");
    let mut nseFence = with(nsFence, "east", "true");
    let mut nswFence = with(nsFence, "west", "true");
    pl.generate_box(0, 1, 1, 0, 4, 1, nseFence, nseFence, false);
    pl.generate_box(0, 3, 4, 0, 4, 4, nseFence, nseFence, false);
    pl.generate_box(0, 3, 14, 0, 4, 14, nseFence, nseFence, false);
    pl.generate_box(0, 1, 17, 0, 4, 17, nseFence, nseFence, false);
    pl.generate_box(4, 1, 1, 4, 4, 1, nswFence, nswFence, false);
    pl.generate_box(4, 3, 4, 4, 4, 4, nswFence, nswFence, false);
    pl.generate_box(4, 3, 14, 4, 4, 14, nswFence, nswFence, false);
    pl.generate_box(4, 1, 17, 4, 4, 17, nswFence, nswFence, false);
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn bridge_end_filler(pl: &mut P<'_, '_>, d: &mut Kind, random: &mut dyn Rng) {
    let Kind::BridgeEndFiller { self_seed } = d else { return };
    let mut selfRandom = legacy(*self_seed as i64);
    for x in 0..=4 {
        for y in 3..=4 {
            let mut z = selfRandom.next_int_bound(8);
            pl.generate_box(x, y, 0, x, y, z, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
        }
    }
    let mut z2 = selfRandom.next_int_bound(8);
    pl.generate_box(0, 5, 0, 0, 5, z2, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    let mut z3 = selfRandom.next_int_bound(8);
    pl.generate_box(4, 5, 0, 4, 5, z3, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    for x2 in 0..=4 {
        let mut z4 = selfRandom.next_int_bound(5);
        pl.generate_box(x2, 2, 0, x2, 2, z4, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    }
    for x3 in 0..=4 {
        for y2 in 0..=1 {
            let mut z5 = selfRandom.next_int_bound(3);
            pl.generate_box(x3, y2, 0, x3, y2, z5, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
        }
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn bridge_crossing(pl: &mut P<'_, '_>, d: &mut Kind, random: &mut dyn Rng) {
    pl.generate_box(7, 3, 0, 11, 4, 18, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 3, 7, 18, 4, 11, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(8, 5, 0, 10, 7, 18, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.generate_box(0, 5, 8, 18, 7, 10, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.generate_box(7, 5, 0, 7, 5, 7, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(7, 5, 11, 7, 5, 18, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(11, 5, 0, 11, 5, 7, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(11, 5, 11, 11, 5, 18, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 5, 7, 7, 5, 7, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(11, 5, 7, 18, 5, 7, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 5, 11, 7, 5, 11, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(11, 5, 11, 18, 5, 11, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(7, 2, 0, 11, 2, 5, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(7, 2, 13, 11, 2, 18, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(7, 0, 0, 11, 1, 3, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(7, 0, 15, 11, 1, 18, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    for x in 7..=11 {
        for z in 0..=2 {
            pl.fill_column_down(ds("minecraft:nether_bricks"), x, -1, z);
            pl.fill_column_down(ds("minecraft:nether_bricks"), x, -1, 18 - z);
        }
    }
    pl.generate_box(0, 2, 7, 5, 2, 11, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(13, 2, 7, 18, 2, 11, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 0, 7, 3, 1, 11, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(15, 0, 7, 18, 1, 11, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    for x2 in 0..=2 {
        for z2 in 7..=11 {
            pl.fill_column_down(ds("minecraft:nether_bricks"), x2, -1, z2);
            pl.fill_column_down(ds("minecraft:nether_bricks"), 18 - x2, -1, z2);
        }
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn room_crossing(pl: &mut P<'_, '_>, d: &mut Kind, random: &mut dyn Rng) {
    pl.generate_box(0, 0, 0, 6, 1, 6, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 2, 0, 6, 7, 6, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.generate_box(0, 2, 0, 1, 6, 0, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 2, 6, 1, 6, 6, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(5, 2, 0, 6, 6, 0, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(5, 2, 6, 6, 6, 6, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 2, 0, 0, 6, 1, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 2, 5, 0, 6, 6, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(6, 2, 0, 6, 6, 1, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(6, 2, 5, 6, 6, 6, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    let mut weFence = with((with(ds("minecraft:nether_brick_fence"), "west", "true")), "east", "true");
    let mut nsFence = with((with(ds("minecraft:nether_brick_fence"), "north", "true")), "south", "true");
    pl.generate_box(2, 6, 0, 4, 6, 0, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(2, 5, 0, 4, 5, 0, weFence, weFence, false);
    pl.generate_box(2, 6, 6, 4, 6, 6, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(2, 5, 6, 4, 5, 6, weFence, weFence, false);
    pl.generate_box(0, 6, 2, 0, 6, 4, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 5, 2, 0, 5, 4, nsFence, nsFence, false);
    pl.generate_box(6, 6, 2, 6, 6, 4, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(6, 5, 2, 6, 5, 4, nsFence, nsFence, false);
    for x in 0..=6 {
        for z in 0..=6 {
            pl.fill_column_down(ds("minecraft:nether_bricks"), x, -1, z);
        }
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn stairs_room(pl: &mut P<'_, '_>, d: &mut Kind, random: &mut dyn Rng) {
    pl.generate_box(0, 0, 0, 6, 1, 6, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 2, 0, 6, 10, 6, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.generate_box(0, 2, 0, 1, 8, 0, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(5, 2, 0, 6, 8, 0, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 2, 1, 0, 8, 6, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(6, 2, 1, 6, 8, 6, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(1, 2, 6, 5, 8, 6, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    let mut weFence = with((with(ds("minecraft:nether_brick_fence"), "west", "true")), "east", "true");
    let mut nsFence = with((with(ds("minecraft:nether_brick_fence"), "north", "true")), "south", "true");
    pl.generate_box(0, 3, 2, 0, 5, 4, nsFence, nsFence, false);
    pl.generate_box(6, 3, 2, 6, 5, 2, nsFence, nsFence, false);
    pl.generate_box(6, 3, 4, 6, 5, 4, nsFence, nsFence, false);
    pl.place_block(ds("minecraft:nether_bricks"), 5, 2, 5);
    pl.generate_box(4, 2, 5, 4, 3, 5, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(3, 2, 5, 3, 4, 5, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(2, 2, 5, 2, 5, 5, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(1, 2, 5, 1, 6, 5, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(1, 7, 1, 5, 7, 4, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(6, 8, 2, 6, 8, 4, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.generate_box(2, 6, 0, 4, 8, 0, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(2, 5, 0, 4, 5, 0, weFence, weFence, false);
    for x in 0..=6 {
        for z in 0..=6 {
            pl.fill_column_down(ds("minecraft:nether_bricks"), x, -1, z);
        }
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn monster_throne(pl: &mut P<'_, '_>, d: &mut Kind, random: &mut dyn Rng) {
    pl.generate_box(0, 2, 0, 6, 7, 7, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.generate_box(1, 0, 0, 5, 1, 7, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(1, 2, 1, 5, 2, 7, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(1, 3, 2, 5, 3, 7, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(1, 4, 3, 5, 4, 7, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(1, 2, 0, 1, 4, 2, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(5, 2, 0, 5, 4, 2, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(1, 5, 2, 1, 5, 3, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(5, 5, 2, 5, 5, 3, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 5, 3, 0, 5, 8, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(6, 5, 3, 6, 5, 8, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(1, 5, 8, 5, 5, 8, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    let mut weFence = with((with(ds("minecraft:nether_brick_fence"), "west", "true")), "east", "true");
    let mut nsFence = with((with(ds("minecraft:nether_brick_fence"), "north", "true")), "south", "true");
    pl.place_block(with(ds("minecraft:nether_brick_fence"), "west", "true"), 1, 6, 3);
    pl.place_block(with(ds("minecraft:nether_brick_fence"), "east", "true"), 5, 6, 3);
    pl.place_block(with((with(ds("minecraft:nether_brick_fence"), "east", "true")), "north", "true"), 0, 6, 3);
    pl.place_block(with((with(ds("minecraft:nether_brick_fence"), "west", "true")), "north", "true"), 6, 6, 3);
    pl.generate_box(0, 6, 4, 0, 6, 7, nsFence, nsFence, false);
    pl.generate_box(6, 6, 4, 6, 6, 7, nsFence, nsFence, false);
    pl.place_block(with((with(ds("minecraft:nether_brick_fence"), "east", "true")), "south", "true"), 0, 6, 8);
    pl.place_block(with((with(ds("minecraft:nether_brick_fence"), "west", "true")), "south", "true"), 6, 6, 8);
    pl.generate_box(1, 6, 8, 5, 6, 8, weFence, weFence, false);
    pl.place_block(with(ds("minecraft:nether_brick_fence"), "east", "true"), 1, 7, 8);
    pl.generate_box(2, 7, 8, 4, 7, 8, weFence, weFence, false);
    pl.place_block(with(ds("minecraft:nether_brick_fence"), "west", "true"), 5, 7, 8);
    pl.place_block(with(ds("minecraft:nether_brick_fence"), "east", "true"), 2, 8, 8);
    pl.place_block(weFence, 3, 8, 8);
    pl.place_block(with(ds("minecraft:nether_brick_fence"), "west", "true"), 4, 8, 8);
    let Kind::MonsterThrone { has_placed_spawner } = d else { return };
    if !*has_placed_spawner {
        let mut pos = pl.world_pos(3, 5, 5);
        if pl.chunk_bb.is_inside_pos(pos) {
            *has_placed_spawner = true;
            pl.level.set_block(pos, ds("minecraft:spawner"), 2);
            set_spawner_entity(pl.level, pos, "minecraft:blaze");
        }
    }
    for x in 0..=6 {
        for z in 0..=6 {
            pl.fill_column_down(ds("minecraft:nether_bricks"), x, -1, z);
        }
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn castle_entrance(pl: &mut P<'_, '_>, d: &mut Kind, random: &mut dyn Rng) {
    pl.generate_box(0, 3, 0, 12, 4, 12, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 5, 0, 12, 13, 12, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.generate_box(0, 5, 0, 1, 12, 12, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(11, 5, 0, 12, 12, 12, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(2, 5, 11, 4, 12, 12, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(8, 5, 11, 10, 12, 12, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(5, 9, 11, 7, 12, 12, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(2, 5, 0, 4, 12, 1, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(8, 5, 0, 10, 12, 1, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(5, 9, 0, 7, 12, 1, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(2, 11, 2, 10, 12, 10, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(5, 8, 0, 7, 8, 0, ds("minecraft:nether_brick_fence"), ds("minecraft:nether_brick_fence"), false);
    let mut weFence = with((with(ds("minecraft:nether_brick_fence"), "west", "true")), "east", "true");
    let mut nsFence = with((with(ds("minecraft:nether_brick_fence"), "north", "true")), "south", "true");
    for i in (1..=11).step_by(2) {
        pl.generate_box(i, 10, 0, i, 11, 0, weFence, weFence, false);
        pl.generate_box(i, 10, 12, i, 11, 12, weFence, weFence, false);
        pl.generate_box(0, 10, i, 0, 11, i, nsFence, nsFence, false);
        pl.generate_box(12, 10, i, 12, 11, i, nsFence, nsFence, false);
        pl.place_block(ds("minecraft:nether_bricks"), i, 13, 0);
        pl.place_block(ds("minecraft:nether_bricks"), i, 13, 12);
        pl.place_block(ds("minecraft:nether_bricks"), 0, 13, i);
        pl.place_block(ds("minecraft:nether_bricks"), 12, 13, i);
        if i != 11 {
            pl.place_block(weFence, i + 1, 13, 0);
            pl.place_block(weFence, i + 1, 13, 12);
            pl.place_block(nsFence, 0, 13, i + 1);
            pl.place_block(nsFence, 12, 13, i + 1);
        }
    }
    pl.place_block(with((with(ds("minecraft:nether_brick_fence"), "north", "true")), "east", "true"), 0, 13, 0);
    pl.place_block(with((with(ds("minecraft:nether_brick_fence"), "south", "true")), "east", "true"), 0, 13, 12);
    pl.place_block(with((with(ds("minecraft:nether_brick_fence"), "south", "true")), "west", "true"), 12, 13, 12);
    pl.place_block(with((with(ds("minecraft:nether_brick_fence"), "north", "true")), "west", "true"), 12, 13, 0);
    for z in (3..=9).step_by(2) {
        pl.generate_box(1, 7, z, 1, 8, z, with(nsFence, "west", "true"), with(nsFence, "west", "true"), false);
        pl.generate_box(11, 7, z, 11, 8, z, with(nsFence, "east", "true"), with(nsFence, "east", "true"), false);
    }
    pl.generate_box(4, 2, 0, 8, 2, 12, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 2, 4, 12, 2, 8, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(4, 0, 0, 8, 1, 3, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(4, 0, 9, 8, 1, 12, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 0, 4, 3, 1, 8, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(9, 0, 4, 12, 1, 8, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    for x in 4..=8 {
        for z2 in 0..=2 {
            pl.fill_column_down(ds("minecraft:nether_bricks"), x, -1, z2);
            pl.fill_column_down(ds("minecraft:nether_bricks"), x, -1, 12 - z2);
        }
    }
    for x2 in 0..=2 {
        for z3 in 4..=8 {
            pl.fill_column_down(ds("minecraft:nether_bricks"), x2, -1, z3);
            pl.fill_column_down(ds("minecraft:nether_bricks"), 12 - x2, -1, z3);
        }
    }
    pl.generate_box(5, 5, 5, 7, 5, 7, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(6, 1, 6, 6, 4, 6, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.place_block(ds("minecraft:nether_bricks"), 6, 0, 6);
    pl.place_block(ds("minecraft:lava"), 6, 5, 6);
    let mut pos = pl.world_pos(6, 5, 6);
    if pl.chunk_bb.is_inside_pos(pos) {
        schedule_fluid_tick(pl.level, pos, ds("minecraft:lava"));
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn castle_stalk_room(pl: &mut P<'_, '_>, d: &mut Kind, random: &mut dyn Rng) {
    pl.generate_box(0, 3, 0, 12, 4, 12, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 5, 0, 12, 13, 12, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.generate_box(0, 5, 0, 1, 12, 12, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(11, 5, 0, 12, 12, 12, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(2, 5, 11, 4, 12, 12, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(8, 5, 11, 10, 12, 12, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(5, 9, 11, 7, 12, 12, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(2, 5, 0, 4, 12, 1, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(8, 5, 0, 10, 12, 1, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(5, 9, 0, 7, 12, 1, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(2, 11, 2, 10, 12, 10, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    let mut weFence = with((with(ds("minecraft:nether_brick_fence"), "west", "true")), "east", "true");
    let mut nsFence = with((with(ds("minecraft:nether_brick_fence"), "north", "true")), "south", "true");
    let mut nswFence = with(nsFence, "west", "true");
    let mut nseFence = with(nsFence, "east", "true");
    for i in (1..=11).step_by(2) {
        pl.generate_box(i, 10, 0, i, 11, 0, weFence, weFence, false);
        pl.generate_box(i, 10, 12, i, 11, 12, weFence, weFence, false);
        pl.generate_box(0, 10, i, 0, 11, i, nsFence, nsFence, false);
        pl.generate_box(12, 10, i, 12, 11, i, nsFence, nsFence, false);
        pl.place_block(ds("minecraft:nether_bricks"), i, 13, 0);
        pl.place_block(ds("minecraft:nether_bricks"), i, 13, 12);
        pl.place_block(ds("minecraft:nether_bricks"), 0, 13, i);
        pl.place_block(ds("minecraft:nether_bricks"), 12, 13, i);
        if i != 11 {
            pl.place_block(weFence, i + 1, 13, 0);
            pl.place_block(weFence, i + 1, 13, 12);
            pl.place_block(nsFence, 0, 13, i + 1);
            pl.place_block(nsFence, 12, 13, i + 1);
        }
    }
    pl.place_block(with((with(ds("minecraft:nether_brick_fence"), "north", "true")), "east", "true"), 0, 13, 0);
    pl.place_block(with((with(ds("minecraft:nether_brick_fence"), "south", "true")), "east", "true"), 0, 13, 12);
    pl.place_block(with((with(ds("minecraft:nether_brick_fence"), "south", "true")), "west", "true"), 12, 13, 12);
    pl.place_block(with((with(ds("minecraft:nether_brick_fence"), "north", "true")), "west", "true"), 12, 13, 0);
    for z in (3..=9).step_by(2) {
        pl.generate_box(1, 7, z, 1, 8, z, nswFence, nswFence, false);
        pl.generate_box(11, 7, z, 11, 8, z, nseFence, nseFence, false);
    }
    let mut stairs = with(ds("minecraft:nether_brick_stairs"), "facing", "north");
    for i2 in 0..=6 {
        let mut z2 = i2 + 4;
        for x in 5..=7 {
            pl.place_block(stairs, x, 5 + i2, z2);
        }
        if z2 >= 5 && z2 <= 8 {
            pl.generate_box(5, 5, z2, 7, i2 + 4, z2, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
        } else if z2 >= 9 && z2 <= 10 {
            pl.generate_box(5, 8, z2, 7, i2 + 4, z2, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
        }
        if i2 >= 1 {
            pl.generate_box(5, 6 + i2, z2, 7, 9 + i2, z2, ds("minecraft:air"), ds("minecraft:air"), false);
        }
    }
    for x2 in 5..=7 {
        pl.place_block(stairs, x2, 12, 11);
    }
    pl.generate_box(5, 6, 7, 5, 7, 7, nseFence, nseFence, false);
    pl.generate_box(7, 6, 7, 7, 7, 7, nswFence, nswFence, false);
    pl.generate_box(5, 13, 12, 7, 13, 12, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.generate_box(2, 5, 2, 3, 5, 3, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(2, 5, 9, 3, 5, 10, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(2, 5, 4, 2, 5, 8, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(9, 5, 2, 10, 5, 3, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(9, 5, 9, 10, 5, 10, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(10, 5, 4, 10, 5, 8, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    let mut eastStairs = with(stairs, "facing", "east");
    let mut westStairs = with(stairs, "facing", "west");
    pl.place_block(westStairs, 4, 5, 2);
    pl.place_block(westStairs, 4, 5, 3);
    pl.place_block(westStairs, 4, 5, 9);
    pl.place_block(westStairs, 4, 5, 10);
    pl.place_block(eastStairs, 8, 5, 2);
    pl.place_block(eastStairs, 8, 5, 3);
    pl.place_block(eastStairs, 8, 5, 9);
    pl.place_block(eastStairs, 8, 5, 10);
    pl.generate_box(3, 4, 4, 4, 4, 8, ds("minecraft:soul_sand"), ds("minecraft:soul_sand"), false);
    pl.generate_box(8, 4, 4, 9, 4, 8, ds("minecraft:soul_sand"), ds("minecraft:soul_sand"), false);
    pl.generate_box(3, 5, 4, 4, 5, 8, ds("minecraft:nether_wart"), ds("minecraft:nether_wart"), false);
    pl.generate_box(8, 5, 4, 9, 5, 8, ds("minecraft:nether_wart"), ds("minecraft:nether_wart"), false);
    pl.generate_box(4, 2, 0, 8, 2, 12, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 2, 4, 12, 2, 8, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(4, 0, 0, 8, 1, 3, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(4, 0, 9, 8, 1, 12, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 0, 4, 3, 1, 8, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(9, 0, 4, 12, 1, 8, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    for x3 in 4..=8 {
        for z3 in 0..=2 {
            pl.fill_column_down(ds("minecraft:nether_bricks"), x3, -1, z3);
            pl.fill_column_down(ds("minecraft:nether_bricks"), x3, -1, 12 - z3);
        }
    }
    for x4 in 0..=2 {
        for z4 in 4..=8 {
            pl.fill_column_down(ds("minecraft:nether_bricks"), x4, -1, z4);
            pl.fill_column_down(ds("minecraft:nether_bricks"), 12 - x4, -1, z4);
        }
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn small_corridor(pl: &mut P<'_, '_>, d: &mut Kind, random: &mut dyn Rng) {
    pl.generate_box(0, 0, 0, 4, 1, 4, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 2, 0, 4, 5, 4, ds("minecraft:air"), ds("minecraft:air"), false);
    let mut nsFence = with((with(ds("minecraft:nether_brick_fence"), "north", "true")), "south", "true");
    pl.generate_box(0, 2, 0, 0, 5, 4, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(4, 2, 0, 4, 5, 4, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 3, 1, 0, 4, 1, nsFence, nsFence, false);
    pl.generate_box(0, 3, 3, 0, 4, 3, nsFence, nsFence, false);
    pl.generate_box(4, 3, 1, 4, 4, 1, nsFence, nsFence, false);
    pl.generate_box(4, 3, 3, 4, 4, 3, nsFence, nsFence, false);
    pl.generate_box(0, 6, 0, 4, 6, 4, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    for x in 0..=4 {
        for z in 0..=4 {
            pl.fill_column_down(ds("minecraft:nether_bricks"), x, -1, z);
        }
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn small_corridor_crossing(pl: &mut P<'_, '_>, d: &mut Kind, random: &mut dyn Rng) {
    pl.generate_box(0, 0, 0, 4, 1, 4, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 2, 0, 4, 5, 4, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.generate_box(0, 2, 0, 0, 5, 0, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(4, 2, 0, 4, 5, 0, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 2, 4, 0, 5, 4, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(4, 2, 4, 4, 5, 4, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 6, 0, 4, 6, 4, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    for x in 0..=4 {
        for z in 0..=4 {
            pl.fill_column_down(ds("minecraft:nether_bricks"), x, -1, z);
        }
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn small_corridor_right_turn(pl: &mut P<'_, '_>, d: &mut Kind, random: &mut dyn Rng) {
    let (Kind::SmallCorridorRightTurn { is_needing_chest } | Kind::SmallCorridorLeftTurn { is_needing_chest }) = d else { return };
    pl.generate_box(0, 0, 0, 4, 1, 4, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 2, 0, 4, 5, 4, ds("minecraft:air"), ds("minecraft:air"), false);
    let mut weFence = with((with(ds("minecraft:nether_brick_fence"), "west", "true")), "east", "true");
    let mut nsFence = with((with(ds("minecraft:nether_brick_fence"), "north", "true")), "south", "true");
    pl.generate_box(0, 2, 0, 0, 5, 4, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 3, 1, 0, 4, 1, nsFence, nsFence, false);
    pl.generate_box(0, 3, 3, 0, 4, 3, nsFence, nsFence, false);
    pl.generate_box(4, 2, 0, 4, 5, 0, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(1, 2, 4, 4, 5, 4, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(1, 3, 4, 1, 4, 4, weFence, weFence, false);
    pl.generate_box(3, 3, 4, 3, 4, 4, weFence, weFence, false);
    if *is_needing_chest && pl.chunk_bb.is_inside_pos(pl.world_pos(1, 2, 3)) {
        *is_needing_chest = false;
        pl.create_chest(random, 1, 2, 3, "minecraft:chests/nether_bridge");
    }
    pl.generate_box(0, 6, 0, 4, 6, 4, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    for x in 0..=4 {
        for z in 0..=4 {
            pl.fill_column_down(ds("minecraft:nether_bricks"), x, -1, z);
        }
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn small_corridor_left_turn(pl: &mut P<'_, '_>, d: &mut Kind, random: &mut dyn Rng) {
    let (Kind::SmallCorridorRightTurn { is_needing_chest } | Kind::SmallCorridorLeftTurn { is_needing_chest }) = d else { return };
    pl.generate_box(0, 0, 0, 4, 1, 4, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 2, 0, 4, 5, 4, ds("minecraft:air"), ds("minecraft:air"), false);
    let mut weFence = with((with(ds("minecraft:nether_brick_fence"), "west", "true")), "east", "true");
    let mut nsFence = with((with(ds("minecraft:nether_brick_fence"), "north", "true")), "south", "true");
    pl.generate_box(4, 2, 0, 4, 5, 4, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(4, 3, 1, 4, 4, 1, nsFence, nsFence, false);
    pl.generate_box(4, 3, 3, 4, 4, 3, nsFence, nsFence, false);
    pl.generate_box(0, 2, 0, 0, 5, 0, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 2, 4, 3, 5, 4, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(1, 3, 4, 1, 4, 4, weFence, weFence, false);
    pl.generate_box(3, 3, 4, 3, 4, 4, weFence, weFence, false);
    if *is_needing_chest && pl.chunk_bb.is_inside_pos(pl.world_pos(3, 2, 3)) {
        *is_needing_chest = false;
        pl.create_chest(random, 3, 2, 3, "minecraft:chests/nether_bridge");
    }
    pl.generate_box(0, 6, 0, 4, 6, 4, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    for x in 0..=4 {
        for z in 0..=4 {
            pl.fill_column_down(ds("minecraft:nether_bricks"), x, -1, z);
        }
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn corridor_stairs(pl: &mut P<'_, '_>, d: &mut Kind, random: &mut dyn Rng) {
    let mut stairs = with(ds("minecraft:nether_brick_stairs"), "facing", "south");
    let mut nsFence = with((with(ds("minecraft:nether_brick_fence"), "north", "true")), "south", "true");
    for step in 0..=9 {
        let floor = (7 - step).max(1);
        let roof = (floor + 5).max(14 - step).min(13);
        let mut z = step;
        pl.generate_box(0, 0, z, 4, floor, z, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
        pl.generate_box(1, floor + 1, z, 3, roof - 1, z, ds("minecraft:air"), ds("minecraft:air"), false);
        if step <= 6 {
            pl.place_block(stairs, 1, floor + 1, z);
            pl.place_block(stairs, 2, floor + 1, z);
            pl.place_block(stairs, 3, floor + 1, z);
        }
        pl.generate_box(0, roof, z, 4, roof, z, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
        pl.generate_box(0, floor + 1, z, 0, roof - 1, z, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
        pl.generate_box(4, floor + 1, z, 4, roof - 1, z, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
        if (step & 1) == 0 {
            pl.generate_box(0, floor + 2, z, 0, floor + 3, z, nsFence, nsFence, false);
            pl.generate_box(4, floor + 2, z, 4, floor + 3, z, nsFence, nsFence, false);
        }
        for x in 0..=4 {
            pl.fill_column_down(ds("minecraft:nether_bricks"), x, -1, z);
        }
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn corridor_t_balcony(pl: &mut P<'_, '_>, d: &mut Kind, random: &mut dyn Rng) {
    let mut nsFence = with((with(ds("minecraft:nether_brick_fence"), "north", "true")), "south", "true");
    let mut weFence = with((with(ds("minecraft:nether_brick_fence"), "west", "true")), "east", "true");
    pl.generate_box(0, 0, 0, 8, 1, 8, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 2, 0, 8, 5, 8, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.generate_box(0, 6, 0, 8, 6, 5, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(0, 2, 0, 2, 5, 0, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(6, 2, 0, 8, 5, 0, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(1, 3, 0, 1, 4, 0, weFence, weFence, false);
    pl.generate_box(7, 3, 0, 7, 4, 0, weFence, weFence, false);
    pl.generate_box(0, 2, 4, 8, 2, 8, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(1, 1, 4, 2, 2, 4, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.generate_box(6, 1, 4, 7, 2, 4, ds("minecraft:air"), ds("minecraft:air"), false);
    pl.generate_box(1, 3, 8, 7, 3, 8, weFence, weFence, false);
    pl.place_block(with((with(ds("minecraft:nether_brick_fence"), "east", "true")), "south", "true"), 0, 3, 8);
    pl.place_block(with((with(ds("minecraft:nether_brick_fence"), "west", "true")), "south", "true"), 8, 3, 8);
    pl.generate_box(0, 3, 6, 0, 3, 7, nsFence, nsFence, false);
    pl.generate_box(8, 3, 6, 8, 3, 7, nsFence, nsFence, false);
    pl.generate_box(0, 3, 4, 0, 5, 5, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(8, 3, 4, 8, 5, 5, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(1, 3, 5, 2, 5, 5, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(6, 3, 5, 7, 5, 5, ds("minecraft:nether_bricks"), ds("minecraft:nether_bricks"), false);
    pl.generate_box(1, 4, 5, 1, 5, 5, weFence, weFence, false);
    pl.generate_box(7, 4, 5, 7, 5, 5, weFence, weFence, false);
    for z in 0..=5 {
        for x in 0..=8 {
            pl.fill_column_down(ds("minecraft:nether_bricks"), x, -1, z);
        }
    }
}
