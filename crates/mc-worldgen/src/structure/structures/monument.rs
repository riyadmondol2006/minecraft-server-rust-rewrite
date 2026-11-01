//! vanilla: `OceanMonumentStructure` + `OceanMonumentPieces`. The start stores only the
//! `MonumentBuilding` piece; its rooms are rebuilt from the large-feature random (as vanilla does
//! in the constructor and in `regeneratePiecesAfterLoad`).

use mc_data::BlockState;
use mc_nbt::{Compound, List, Tag};

use crate::structure::block::{default_state, is};
use crate::structure::geom::{BlockPos, BoundingBox, Direction};
use crate::structure::level::StructureLevel;
use crate::structure::nbt::put;
use crate::structure::piece::{Frame, PieceData, PieceType, Placer, StructurePiece, make_bounding_box};
use crate::structure::rand::{Rng, WorldgenRandom, shuffle};
use crate::structure::{GenCtx, GenerationStub, Heightmap, StubPieces};

type P<'a, 'l> = Placer<'a, 'l>;

pub const DOWN: usize = 0;
pub const UP: usize = 1;
pub const NORTH: usize = 2;
pub const SOUTH: usize = 3;
pub const WEST: usize = 4;
pub const EAST: usize = 5;
const OPPOSITE: [usize; 6] = [UP, DOWN, SOUTH, NORTH, EAST, WEST];
const STEP: [(i32, i32, i32); 6] = [(0, -1, 0), (0, 1, 0), (0, 0, -1), (0, 0, 1), (-1, 0, 0), (1, 0, 0)];

fn room_index(x: i32, y: i32, z: i32) -> i32 {
    y * 25 + z * 5 + x
}

/// vanilla: `OceanMonumentPieces.RoomDefinition` (rooms live in an arena, links are indices).
#[derive(Clone, Debug)]
pub struct RoomDef {
    pub index: i32,
    pub connections: [Option<usize>; 6],
    pub has_opening: [bool; 6],
    pub claimed: bool,
    pub is_source: bool,
    pub scan_index: i32,
}

impl RoomDef {
    fn new(index: i32) -> RoomDef {
        RoomDef { index, connections: [None; 6], has_opening: [false; 6], claimed: false, is_source: false, scan_index: 0 }
    }
    pub fn conn(&self, d: usize) -> Option<usize> {
        self.connections[d]
    }
    /// A connection the layout guarantees (vanilla would throw on `null`).
    pub fn link<'r>(&self, rooms: &'r [RoomDef], d: usize) -> &'r RoomDef {
        &rooms[self.connections[d].expect("monument room link")]
    }
    pub fn count_openings(&self) -> i32 {
        self.has_opening.iter().filter(|&&o| o).count() as i32
    }
    fn is_special(&self) -> bool {
        self.index >= 75
    }
}

fn set_connection(rooms: &mut [RoomDef], a: usize, d: usize, b: usize) {
    rooms[a].connections[d] = Some(b);
    rooms[b].connections[OPPOSITE[d]] = Some(a);
}

/// vanilla: `RoomDefinition.findSource`.
fn find_source(rooms: &mut [RoomDef], i: usize, scan: i32) -> bool {
    if rooms[i].is_source {
        return true;
    }
    rooms[i].scan_index = scan;
    for d in 0..6 {
        if let Some(c) = rooms[i].connections[d]
            && rooms[i].has_opening[d]
            && rooms[c].scan_index != scan
            && find_source(rooms, c, scan)
        {
            return true;
        }
    }
    false
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomKind {
    Entry,
    Simple { main_design: i32 },
    SimpleTop,
    DoubleY,
    DoubleX,
    DoubleZ,
    DoubleXY,
    DoubleYZ,
    Core,
    Wing { main_design: i32 },
    Penthouse,
}

/// One room piece of the building (vanilla `MonumentBuilding.childPieces`).
#[derive(Clone, Debug)]
pub struct Child {
    pub ty: PieceType,
    pub frame: Frame,
    pub room: Option<usize>,
    pub kind: RoomKind,
}

#[derive(Clone, Debug)]
pub struct Data {
    pub rooms: Vec<RoomDef>,
    pub children: Vec<Child>,
}

/// vanilla: `OceanMonumentPiece.makeBoundingBox(orientation, definition, w, h, d)`.
fn room_box(o: Direction, index: i32, w: i32, h: i32, d: i32) -> BoundingBox {
    let (rx, rz, ry) = (index % 5, (index / 5) % 5, index / 25);
    let mut b = make_bounding_box(0, 0, 0, o, w * 8, h * 4, d * 8);
    match o {
        Direction::North => b.move_by(rx * 8, ry * 4, -(rz + d) * 8 + 1),
        Direction::South => b.move_by(rx * 8, ry * 4, rz * 8),
        Direction::West => b.move_by(-(rz + d) * 8 + 1, ry * 4, rx * 8),
        _ => b.move_by(rz * 8, ry * 4, rx * 8),
    };
    b
}

/// vanilla: the `MonumentBuilding` constructor (`generateRoomGraph` + room fitters).
pub fn build(random: &mut dyn Rng, west: i32, north: i32, o: Direction) -> (BoundingBox, Data) {
    let bb = make_bounding_box(west, 39, north, o, 58, 23, 58);
    let frame = Frame::new(bb, Some(o));
    // generateRoomGraph
    let mut rooms: Vec<RoomDef> = Vec::new();
    let mut grid: [Option<usize>; 75] = [None; 75];
    let add = |rooms: &mut Vec<RoomDef>, grid: &mut [Option<usize>; 75], i: i32| {
        rooms.push(RoomDef::new(i));
        grid[i as usize] = Some(rooms.len() - 1);
    };
    for (y, xs, zs) in [(0, 0..5, 0..4), (1, 0..5, 0..4), (2, 1..4, 0..2)] {
        for x in xs {
            for z in zs.clone() {
                add(&mut rooms, &mut grid, room_index(x, y, z));
            }
        }
    }
    let source = grid[room_index(2, 0, 0) as usize].expect("source room");
    for x in 0..5 {
        for z in 0..5 {
            for y in 0..3 {
                let Some(r) = grid[room_index(x, y, z) as usize] else { continue };
                for (d, (sx, sy, sz)) in STEP.iter().enumerate() {
                    let (nx, ny, nz) = (x + sx, y + sy, z + sz);
                    if (0..5).contains(&nx)
                        && (0..5).contains(&nz)
                        && (0..3).contains(&ny)
                        && let Some(n) = grid[room_index(nx, ny, nz) as usize]
                    {
                        if nz == z {
                            set_connection(&mut rooms, r, d, n);
                        } else {
                            set_connection(&mut rooms, r, OPPOSITE[d], n);
                        }
                    }
                }
            }
        }
    }
    rooms.push(RoomDef::new(1003));
    let roof = rooms.len() - 1;
    rooms.push(RoomDef::new(1001));
    let left_wing = rooms.len() - 1;
    rooms.push(RoomDef::new(1002));
    let right_wing = rooms.len() - 1;
    set_connection(&mut rooms, grid[room_index(2, 2, 0) as usize].expect("top"), UP, roof);
    set_connection(&mut rooms, grid[room_index(0, 1, 0) as usize].expect("left"), SOUTH, left_wing);
    set_connection(&mut rooms, grid[room_index(4, 1, 0) as usize].expect("right"), SOUTH, right_wing);
    for r in [roof, left_wing, right_wing] {
        rooms[r].claimed = true;
    }
    rooms[source].is_source = true;
    let core = grid[room_index(random.next_int_bound(4), 0, 2) as usize].expect("core room");
    rooms[core].claimed = true;
    let link = |rooms: &[RoomDef], r: usize, d: usize| rooms[r].connections[d].expect("monument core link");
    let ce = link(&rooms, core, EAST);
    let cn = link(&rooms, core, NORTH);
    let cen = link(&rooms, ce, NORTH);
    let cu = link(&rooms, core, UP);
    let ceu = link(&rooms, ce, UP);
    let cnu = link(&rooms, cn, UP);
    let cenu = link(&rooms, cen, UP);
    for r in [ce, cn, cen, cu, ceu, cnu, cenu] {
        rooms[r].claimed = true;
    }
    let mut defs: Vec<usize> = Vec::new();
    for g in grid.iter().flatten() {
        let r = *g;
        for d in 0..6 {
            rooms[r].has_opening[d] = rooms[r].connections[d].is_some();
        }
        defs.push(r);
    }
    for d in 0..6 {
        rooms[roof].has_opening[d] = rooms[roof].connections[d].is_some();
    }
    shuffle(&mut defs, random);
    let mut scan = 1;
    for &r in &defs {
        let (mut closed, mut attempts) = (0, 0);
        while closed < 2 && attempts < 5 {
            attempts += 1;
            let f = random.next_int_bound(6) as usize;
            if rooms[r].has_opening[f] {
                let of = OPPOSITE[f];
                let c = rooms[r].connections[f].expect("opening without connection");
                rooms[r].has_opening[f] = false;
                rooms[c].has_opening[of] = false;
                // vanilla: findSource(scanIndex++) && connections[f].findSource(scanIndex++)
                let a = find_source(&mut rooms, r, scan);
                scan += 1;
                let ok = a && {
                    let b = find_source(&mut rooms, c, scan);
                    scan += 1;
                    b
                };
                if ok {
                    closed += 1;
                } else {
                    rooms[r].has_opening[f] = true;
                    rooms[c].has_opening[of] = true;
                }
            }
        }
    }
    defs.push(roof);
    defs.push(left_wing);
    defs.push(right_wing);
    // children
    rooms[source].claimed = true;
    let mut children = vec![
        Child {
            ty: PieceType::OceanMonumentEntryRoom,
            frame: Frame::new(room_box(o, rooms[source].index, 1, 1, 1), Some(o)),
            room: Some(source),
            kind: RoomKind::Entry,
        },
        Child {
            ty: PieceType::OceanMonumentCoreRoom,
            frame: Frame::new(room_box(o, rooms[core].index, 2, 2, 2), Some(o)),
            room: Some(core),
            kind: RoomKind::Core,
        },
    ];
    for &r in &defs {
        if rooms[r].claimed || rooms[r].is_special() {
            continue;
        }
        let open = |rooms: &[RoomDef], r: usize, d: usize| rooms[r].has_opening[d] && !rooms[link(rooms, r, d)].claimed;
        let (ty, kind, src, dims) = if open(&rooms, r, EAST) && open(&rooms, r, UP) && {
            let e = link(&rooms, r, EAST);
            open(&rooms, e, UP)
        } {
            let e = link(&rooms, r, EAST);
            for x in [r, e, link(&rooms, r, UP), link(&rooms, e, UP)] {
                rooms[x].claimed = true;
            }
            (PieceType::OceanMonumentDoubleXYRoom, RoomKind::DoubleXY, r, (2, 2, 1))
        } else if open(&rooms, r, NORTH) && open(&rooms, r, UP) && {
            let n = link(&rooms, r, NORTH);
            open(&rooms, n, UP)
        } {
            let n = link(&rooms, r, NORTH);
            for x in [r, n, link(&rooms, r, UP), link(&rooms, n, UP)] {
                rooms[x].claimed = true;
            }
            (PieceType::OceanMonumentDoubleYZRoom, RoomKind::DoubleYZ, r, (1, 2, 2))
        } else if open(&rooms, r, NORTH) {
            // FitDoubleZRoom.create: the south fallback is unreachable after `fits`
            let n = link(&rooms, r, NORTH);
            rooms[r].claimed = true;
            rooms[n].claimed = true;
            (PieceType::OceanMonumentDoubleZRoom, RoomKind::DoubleZ, r, (1, 1, 2))
        } else if open(&rooms, r, EAST) {
            let e = link(&rooms, r, EAST);
            rooms[r].claimed = true;
            rooms[e].claimed = true;
            (PieceType::OceanMonumentDoubleXRoom, RoomKind::DoubleX, r, (2, 1, 1))
        } else if open(&rooms, r, UP) {
            let u = link(&rooms, r, UP);
            rooms[r].claimed = true;
            rooms[u].claimed = true;
            (PieceType::OceanMonumentDoubleYRoom, RoomKind::DoubleY, r, (1, 2, 1))
        } else if ![WEST, EAST, NORTH, SOUTH, UP].iter().any(|&d| rooms[r].has_opening[d]) {
            rooms[r].claimed = true;
            (PieceType::OceanMonumentSimpleTopRoom, RoomKind::SimpleTop, r, (1, 1, 1))
        } else {
            rooms[r].claimed = true;
            let main_design = random.next_int_bound(3);
            (PieceType::OceanMonumentSimpleRoom, RoomKind::Simple { main_design }, r, (1, 1, 1))
        };
        let b = room_box(o, rooms[src].index, dims.0, dims.1, dims.2);
        children.push(Child { ty, frame: Frame::new(b, Some(o)), room: Some(src), kind });
    }
    let offset = frame.world_pos(9, 0, 22);
    for c in &mut children {
        c.frame.bb.move_by(offset.x, offset.y, offset.z);
    }
    let corners = |a: BlockPos, b: BlockPos| BoundingBox::from_corners(a, b);
    let left = corners(frame.world_pos(1, 1, 1), frame.world_pos(23, 8, 21));
    let right = corners(frame.world_pos(34, 1, 1), frame.world_pos(56, 8, 21));
    let pent = corners(frame.world_pos(22, 13, 22), frame.world_pos(35, 17, 35));
    let wing_random = random.next_int();
    children.push(Child {
        ty: PieceType::OceanMonumentWingRoom,
        frame: Frame::new(left, Some(o)),
        room: None,
        kind: RoomKind::Wing { main_design: wing_random & 1 },
    });
    children.push(Child {
        ty: PieceType::OceanMonumentWingRoom,
        frame: Frame::new(right, Some(o)),
        room: None,
        kind: RoomKind::Wing { main_design: wing_random.wrapping_add(1) & 1 },
    });
    children.push(Child { ty: PieceType::OceanMonumentPenthouse, frame: Frame::new(pent, Some(o)), room: None, kind: RoomKind::Penthouse });
    (bb, Data { rooms, children })
}

/// vanilla: `OceanMonumentStructure.findGenerationPoint`.
pub fn find_generation_point<'s>(ctx: &mut GenCtx<'_>) -> Option<GenerationStub<'s>> {
    let (x, z) = ((ctx.chunk.x << 4) + 9, (ctx.chunk.z << 4) + 9);
    let sea = ctx.g.sea_level();
    for b in ctx.biomes_within(x, sea, z, 29) {
        let name = ctx.biome_name(b).to_string();
        if !ctx.g.reg.biome_tag_contains("minecraft:required_ocean_monument_surrounding", &name) {
            return None;
        }
    }
    let position = ctx.top_of_chunk_center(Heightmap::OceanFloorWg);
    Some(GenerationStub {
        position,
        pieces: StubPieces::Deferred(Box::new(|ctx: &mut GenCtx<'_>| {
            let (west, north) = ((ctx.chunk.x << 4) - 29, (ctx.chunk.z << 4) - 29);
            let o = Direction::random_horizontal(&mut ctx.random);
            let (bb, data) = build(&mut ctx.random, west, north, o);
            vec![StructurePiece {
                ty: PieceType::OceanMonumentBuilding,
                frame: Frame::new(bb, Some(o)),
                gen_depth: 0,
                data: PieceData::Monument(Box::new(data)),
            }]
        })),
    })
}

/// vanilla: `OceanMonumentStructure.regeneratePiecesAfterLoad` for a loaded building piece.
pub fn regenerate(
    seed: i64,
    chunk_x: i32,
    chunk_z: i32,
    saved: &BoundingBox,
    orientation: Option<Direction>,
) -> (BoundingBox, Direction, Data) {
    let mut random = WorldgenRandom::legacy(0);
    random.set_large_feature_seed(seed, chunk_x, chunk_z);
    let default = Direction::random_horizontal(&mut random);
    let o = orientation.unwrap_or(default);
    let (bb, data) = build(&mut random, saved.min_x, saved.min_z, o);
    (bb, o, data)
}

/// Piece NBT: monument pieces save nothing beyond the common fields.
pub fn save(_p: &StructurePiece, _d: &Data, _c: &mut Compound) {}

// ------------------------------------------------------------------------------------- placement

fn ds(name: &str) -> BlockState {
    default_state(name)
}
fn gray() -> BlockState {
    ds("minecraft:prismarine")
}
fn light() -> BlockState {
    ds("minecraft:prismarine_bricks")
}
fn black() -> BlockState {
    ds("minecraft:dark_prismarine")
}
fn lamp() -> BlockState {
    ds("minecraft:sea_lantern")
}
fn water() -> BlockState {
    ds("minecraft:water")
}

/// vanilla: `OceanMonumentPiece.generateWaterBox`.
fn water_box(pl: &mut P<'_, '_>, x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32) {
    let sea = pl.level.sea_level();
    let w = water();
    for y in y0..=y1 {
        for x in x0..=x1 {
            for z in z0..=z1 {
                let b = pl.get_block(x, y, z);
                let keep = ["minecraft:ice", "minecraft:packed_ice", "minecraft:blue_ice", "minecraft:water"].iter().any(|n| is(b, n));
                if !keep {
                    if pl.f.world_y(y) >= sea && b != w {
                        pl.place_block(BlockState::AIR, x, y, z);
                    } else {
                        pl.place_block(w, x, y, z);
                    }
                }
            }
        }
    }
}

/// vanilla: `OceanMonumentPiece.generateDefaultFloor`.
fn default_floor(pl: &mut P<'_, '_>, xo: i32, zo: i32, down_opening: bool) {
    let (g, l) = (gray(), light());
    if down_opening {
        pl.generate_box(xo, 0, zo, xo + 2, 0, zo + 7, g, g, false);
        pl.generate_box(xo + 5, 0, zo, xo + 7, 0, zo + 7, g, g, false);
        pl.generate_box(xo + 3, 0, zo, xo + 4, 0, zo + 2, g, g, false);
        pl.generate_box(xo + 3, 0, zo + 5, xo + 4, 0, zo + 7, g, g, false);
        pl.generate_box(xo + 3, 0, zo + 2, xo + 4, 0, zo + 2, l, l, false);
        pl.generate_box(xo + 3, 0, zo + 5, xo + 4, 0, zo + 5, l, l, false);
        pl.generate_box(xo + 2, 0, zo + 3, xo + 2, 0, zo + 4, l, l, false);
        pl.generate_box(xo + 5, 0, zo + 3, xo + 5, 0, zo + 4, l, l, false);
    } else {
        pl.generate_box(xo, 0, zo, xo + 7, 0, zo + 7, g, g, false);
    }
}

/// vanilla: `OceanMonumentPiece.generateBoxOnFillOnly`.
#[allow(clippy::too_many_arguments)]
fn box_on_fill_only(pl: &mut P<'_, '_>, x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32, target: BlockState) {
    let w = water();
    for y in y0..=y1 {
        for x in x0..=x1 {
            for z in z0..=z1 {
                if pl.get_block(x, y, z) == w {
                    pl.place_block(target, x, y, z);
                }
            }
        }
    }
}

/// vanilla: `OceanMonumentPiece.chunkIntersects`.
fn chunk_intersects(pl: &mut P<'_, '_>, x0: i32, z0: i32, x1: i32, z1: i32) -> bool {
    let (wx0, wz0) = (pl.f.world_x(x0, z0), pl.f.world_z(x0, z0));
    let (wx1, wz1) = (pl.f.world_x(x1, z1), pl.f.world_z(x1, z1));
    pl.chunk_bb.intersects_xz(wx0.min(wx1), wz0.min(wz1), wx0.max(wx1), wz0.max(wz1))
}

/// vanilla: `OceanMonumentPiece.spawnElder` (entity recorded with its spawn position and full
/// health; mob randomisation from `finalizeSpawn` uses the level random and is not reproduced).
fn spawn_elder(pl: &mut P<'_, '_>, x: i32, y: i32, z: i32) {
    let pos = pl.world_pos(x, y, z);
    if !pl.chunk_bb.is_inside_pos(pos) {
        return;
    }
    let mut e = Compound::new();
    put(&mut e, "id", "minecraft:elder_guardian");
    e.insert("Pos".into(), Tag::List(List::Double(vec![pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5])));
    e.insert("Rotation".into(), Tag::List(List::Float(vec![0.0, 0.0])));
    put(&mut e, "Health", 80.0f32);
    pl.level.add_entity(e);
}

/// vanilla: `MonumentBuilding.postProcess` (+ the room pieces it owns).
pub fn post_process(p: &mut StructurePiece, level: &mut dyn StructureLevel, random: &mut dyn Rng, chunk_bb: BoundingBox) {
    let frame = p.frame;
    let PieceData::Monument(d) = &p.data else { return };
    let water_height = level.sea_level().max(64) - frame.bb.min_y;
    {
        let mut placer = Placer::new(frame, level, chunk_bb);
        let pl = &mut placer;
        water_box(pl, 0, 0, 0, 58, water_height, 58);
        wing(pl, false, 0, random);
        wing(pl, true, 33, random);
        entrance_archs(pl, random);
        entrance_wall(pl, random);
        roof_piece(pl, random);
        lower_wall(pl, random);
        middle_wall(pl, random);
        upper_wall(pl, random);
        for px in 0..7 {
            let mut pz = 0;
            while pz < 7 {
                if pz == 0 && px == 3 {
                    pz = 6;
                }
                let (bx, bz) = (px * 9, pz * 9);
                for w in 0..4 {
                    for dd in 0..4 {
                        pl.place_block(light(), bx + w, 0, bz + dd);
                        pl.fill_column_down(light(), bx + w, -1, bz + dd);
                    }
                }
                if px == 0 || px == 6 {
                    pz += 1;
                } else {
                    pz += 6;
                }
            }
        }
        for i in 0..5 {
            water_box(pl, -1 - i, i * 2, -1 - i, -1 - i, 23, 58 + i);
            water_box(pl, 58 + i, i * 2, -1 - i, 58 + i, 23, 58 + i);
            water_box(pl, -i, i * 2, -1 - i, 57 + i, 23, -1 - i);
            water_box(pl, -i, i * 2, 58 + i, 57 + i, 23, 58 + i);
        }
    }
    let rooms = &d.rooms;
    for c in &d.children {
        if !c.frame.bb.intersects(&chunk_bb) {
            continue;
        }
        let mut placer = Placer::new(c.frame, level, chunk_bb);
        let pl = &mut placer;
        let rd = c.room.map(|r| &rooms[r]);
        match (c.kind, rd) {
            (RoomKind::Entry, Some(rd)) => entry_room(pl, rooms, rd, random),
            (RoomKind::Simple { main_design }, Some(rd)) => simple_room(pl, rooms, rd, main_design, random),
            (RoomKind::SimpleTop, Some(rd)) => simple_top_room(pl, rooms, rd, random),
            (RoomKind::DoubleY, Some(rd)) => double_y_room(pl, rooms, rd, random),
            (RoomKind::DoubleX, Some(rd)) => double_x_room(pl, rooms, rd, random),
            (RoomKind::DoubleZ, Some(rd)) => double_z_room(pl, rooms, rd, random),
            (RoomKind::DoubleXY, Some(rd)) => double_xy_room(pl, rooms, rd, random),
            (RoomKind::DoubleYZ, Some(rd)) => double_yz_room(pl, rooms, rd, random),
            (RoomKind::Core, Some(rd)) => core_room(pl, rooms, rd, random),
            (RoomKind::Wing { main_design }, _) => wing_room(pl, main_design, random),
            (RoomKind::Penthouse, _) => penthouse(pl, random),
            _ => {}
        }
    }
}

// ----------------------------------------------------- drawing code (mechanically ported bodies)

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn wing(pl: &mut P<'_, '_>, isFlipped: bool, xoff: i32, random: &mut dyn Rng) {
    let mut i: i32;
    let mut i2: i32;
    if chunk_intersects(pl, xoff, 0, xoff + 23, 20) {
        pl.generate_box(xoff + 0, 0, 0, xoff + 24, 0, 20, gray(), gray(), false);
        water_box(pl, xoff + 0, 1, 0, xoff + 24, 10, 20);
        for i3 in 0..4 {
            pl.generate_box(xoff + i3, i3 + 1, i3, xoff + i3, i3 + 1, 20, light(), light(), false);
            pl.generate_box(xoff + i3 + 7, i3 + 5, i3 + 7, xoff + i3 + 7, i3 + 5, 20, light(), light(), false);
            pl.generate_box((xoff + 17) - i3, i3 + 5, i3 + 7, (xoff + 17) - i3, i3 + 5, 20, light(), light(), false);
            pl.generate_box((xoff + 24) - i3, i3 + 1, i3, (xoff + 24) - i3, i3 + 1, 20, light(), light(), false);
            pl.generate_box(xoff + i3 + 1, i3 + 1, i3, (xoff + 23) - i3, i3 + 1, i3, light(), light(), false);
            pl.generate_box(xoff + i3 + 8, i3 + 5, i3 + 7, (xoff + 16) - i3, i3 + 5, i3 + 7, light(), light(), false);
        }
        pl.generate_box(xoff + 4, 4, 4, xoff + 6, 4, 20, gray(), gray(), false);
        pl.generate_box(xoff + 7, 4, 4, xoff + 17, 4, 6, gray(), gray(), false);
        pl.generate_box(xoff + 18, 4, 4, xoff + 20, 4, 20, gray(), gray(), false);
        pl.generate_box(xoff + 11, 8, 11, xoff + 13, 8, 20, gray(), gray(), false);
        pl.place_block(light(), xoff + 12, 9, 12);
        pl.place_block(light(), xoff + 12, 9, 15);
        pl.place_block(light(), xoff + 12, 9, 18);
        let mut leftPos = xoff + (if isFlipped { 19 } else { 5 });
        let mut rightPos = xoff + (if isFlipped { 5 } else { 19 });
        for z in (5..=20).rev().step_by(3) {
            pl.place_block(light(), leftPos, 5, z);
        }
        for z2 in (7..=19).rev().step_by(3) {
            pl.place_block(light(), rightPos, 5, z2);
        }
        for i4 in 0..4 {
            if isFlipped {
                i = xoff + 24;
                i2 = 17 - (i4 * 3);
            } else {
                i = xoff + 17;
                i2 = i4 * 3;
            }
            let mut pos = i - i2;
            pl.place_block(light(), pos, 5, 5);
        }
        pl.place_block(light(), rightPos, 5, 5);
        pl.generate_box(xoff + 11, 1, 12, xoff + 13, 7, 12, gray(), gray(), false);
        pl.generate_box(xoff + 12, 1, 11, xoff + 12, 7, 13, gray(), gray(), false);
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn entrance_archs(pl: &mut P<'_, '_>, random: &mut dyn Rng) {
    if chunk_intersects(pl, 22, 5, 35, 17) {
        water_box(pl, 25, 0, 0, 32, 8, 20);
        for i in 0..4 {
            pl.generate_box(24, 2, 5 + (i * 4), 24, 4, 5 + (i * 4), light(), light(), false);
            pl.generate_box(22, 4, 5 + (i * 4), 23, 4, 5 + (i * 4), light(), light(), false);
            pl.place_block(light(), 25, 5, 5 + (i * 4));
            pl.place_block(light(), 26, 6, 5 + (i * 4));
            pl.place_block(lamp(), 26, 5, 5 + (i * 4));
            pl.generate_box(33, 2, 5 + (i * 4), 33, 4, 5 + (i * 4), light(), light(), false);
            pl.generate_box(34, 4, 5 + (i * 4), 35, 4, 5 + (i * 4), light(), light(), false);
            pl.place_block(light(), 32, 5, 5 + (i * 4));
            pl.place_block(light(), 31, 6, 5 + (i * 4));
            pl.place_block(lamp(), 31, 5, 5 + (i * 4));
            pl.generate_box(27, 6, 5 + (i * 4), 30, 6, 5 + (i * 4), gray(), gray(), false);
        }
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn entrance_wall(pl: &mut P<'_, '_>, random: &mut dyn Rng) {
    if chunk_intersects(pl, 15, 20, 42, 21) {
        pl.generate_box(15, 0, 21, 42, 0, 21, gray(), gray(), false);
        water_box(pl, 26, 1, 21, 31, 3, 21);
        pl.generate_box(21, 12, 21, 36, 12, 21, gray(), gray(), false);
        pl.generate_box(17, 11, 21, 40, 11, 21, gray(), gray(), false);
        pl.generate_box(16, 10, 21, 41, 10, 21, gray(), gray(), false);
        pl.generate_box(15, 7, 21, 42, 9, 21, gray(), gray(), false);
        pl.generate_box(16, 6, 21, 41, 6, 21, gray(), gray(), false);
        pl.generate_box(17, 5, 21, 40, 5, 21, gray(), gray(), false);
        pl.generate_box(21, 4, 21, 36, 4, 21, gray(), gray(), false);
        pl.generate_box(22, 3, 21, 26, 3, 21, gray(), gray(), false);
        pl.generate_box(31, 3, 21, 35, 3, 21, gray(), gray(), false);
        pl.generate_box(23, 2, 21, 25, 2, 21, gray(), gray(), false);
        pl.generate_box(32, 2, 21, 34, 2, 21, gray(), gray(), false);
        pl.generate_box(28, 4, 20, 29, 4, 21, light(), light(), false);
        pl.place_block(light(), 27, 3, 21);
        pl.place_block(light(), 30, 3, 21);
        pl.place_block(light(), 26, 2, 21);
        pl.place_block(light(), 31, 2, 21);
        pl.place_block(light(), 25, 1, 21);
        pl.place_block(light(), 32, 1, 21);
        for i in 0..7 {
            pl.place_block(black(), 28 - i, 6 + i, 21);
            pl.place_block(black(), 29 + i, 6 + i, 21);
        }
        for i2 in 0..4 {
            pl.place_block(black(), 28 - i2, 9 + i2, 21);
            pl.place_block(black(), 29 + i2, 9 + i2, 21);
        }
        pl.place_block(black(), 28, 12, 21);
        pl.place_block(black(), 29, 12, 21);
        for i3 in 0..3 {
            pl.place_block(black(), 22 - (i3 * 2), 8, 21);
            pl.place_block(black(), 22 - (i3 * 2), 9, 21);
            pl.place_block(black(), 35 + (i3 * 2), 8, 21);
            pl.place_block(black(), 35 + (i3 * 2), 9, 21);
        }
        water_box(pl, 15, 13, 21, 42, 15, 21);
        water_box(pl, 15, 1, 21, 15, 6, 21);
        water_box(pl, 16, 1, 21, 16, 5, 21);
        water_box(pl, 17, 1, 21, 20, 4, 21);
        water_box(pl, 21, 1, 21, 21, 3, 21);
        water_box(pl, 22, 1, 21, 22, 2, 21);
        water_box(pl, 23, 1, 21, 24, 1, 21);
        water_box(pl, 42, 1, 21, 42, 6, 21);
        water_box(pl, 41, 1, 21, 41, 5, 21);
        water_box(pl, 37, 1, 21, 40, 4, 21);
        water_box(pl, 36, 1, 21, 36, 3, 21);
        water_box(pl, 33, 1, 21, 34, 1, 21);
        water_box(pl, 35, 1, 21, 35, 2, 21);
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn roof_piece(pl: &mut P<'_, '_>, random: &mut dyn Rng) {
    if chunk_intersects(pl, 21, 21, 36, 36) {
        pl.generate_box(21, 0, 22, 36, 0, 36, gray(), gray(), false);
        water_box(pl, 21, 1, 22, 36, 23, 36);
        for i in 0..4 {
            pl.generate_box(21 + i, 13 + i, 21 + i, 36 - i, 13 + i, 21 + i, light(), light(), false);
            pl.generate_box(21 + i, 13 + i, 36 - i, 36 - i, 13 + i, 36 - i, light(), light(), false);
            pl.generate_box(21 + i, 13 + i, 22 + i, 21 + i, 13 + i, 35 - i, light(), light(), false);
            pl.generate_box(36 - i, 13 + i, 22 + i, 36 - i, 13 + i, 35 - i, light(), light(), false);
        }
        pl.generate_box(25, 16, 25, 32, 16, 32, gray(), gray(), false);
        pl.generate_box(25, 17, 25, 25, 19, 25, light(), light(), false);
        pl.generate_box(32, 17, 25, 32, 19, 25, light(), light(), false);
        pl.generate_box(25, 17, 32, 25, 19, 32, light(), light(), false);
        pl.generate_box(32, 17, 32, 32, 19, 32, light(), light(), false);
        pl.place_block(light(), 26, 20, 26);
        pl.place_block(light(), 27, 21, 27);
        pl.place_block(lamp(), 27, 20, 27);
        pl.place_block(light(), 26, 20, 31);
        pl.place_block(light(), 27, 21, 30);
        pl.place_block(lamp(), 27, 20, 30);
        pl.place_block(light(), 31, 20, 31);
        pl.place_block(light(), 30, 21, 30);
        pl.place_block(lamp(), 30, 20, 30);
        pl.place_block(light(), 31, 20, 26);
        pl.place_block(light(), 30, 21, 27);
        pl.place_block(lamp(), 30, 20, 27);
        pl.generate_box(28, 21, 27, 29, 21, 27, gray(), gray(), false);
        pl.generate_box(27, 21, 28, 27, 21, 29, gray(), gray(), false);
        pl.generate_box(28, 21, 30, 29, 21, 30, gray(), gray(), false);
        pl.generate_box(30, 21, 28, 30, 21, 29, gray(), gray(), false);
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn lower_wall(pl: &mut P<'_, '_>, random: &mut dyn Rng) {
    if chunk_intersects(pl, 0, 21, 6, 58) {
        pl.generate_box(0, 0, 21, 6, 0, 57, gray(), gray(), false);
        water_box(pl, 0, 1, 21, 6, 7, 57);
        pl.generate_box(4, 4, 21, 6, 4, 53, gray(), gray(), false);
        for i in 0..4 {
            pl.generate_box(i, i + 1, 21, i, i + 1, 57 - i, light(), light(), false);
        }
        for z in (23..53).step_by(3) {
            pl.place_block(light(), 5, 5, z);
        }
        pl.place_block(light(), 5, 5, 52);
        for i2 in 0..4 {
            pl.generate_box(i2, i2 + 1, 21, i2, i2 + 1, 57 - i2, light(), light(), false);
        }
        pl.generate_box(4, 1, 52, 6, 3, 52, gray(), gray(), false);
        pl.generate_box(5, 1, 51, 5, 3, 53, gray(), gray(), false);
    }
    if chunk_intersects(pl, 51, 21, 58, 58) {
        pl.generate_box(51, 0, 21, 57, 0, 57, gray(), gray(), false);
        water_box(pl, 51, 1, 21, 57, 7, 57);
        pl.generate_box(51, 4, 21, 53, 4, 53, gray(), gray(), false);
        for i3 in 0..4 {
            pl.generate_box(57 - i3, i3 + 1, 21, 57 - i3, i3 + 1, 57 - i3, light(), light(), false);
        }
        for z2 in (23..53).step_by(3) {
            pl.place_block(light(), 52, 5, z2);
        }
        pl.place_block(light(), 52, 5, 52);
        pl.generate_box(51, 1, 52, 53, 3, 52, gray(), gray(), false);
        pl.generate_box(52, 1, 51, 52, 3, 53, gray(), gray(), false);
    }
    if chunk_intersects(pl, 0, 51, 57, 57) {
        pl.generate_box(7, 0, 51, 50, 0, 57, gray(), gray(), false);
        water_box(pl, 7, 1, 51, 50, 10, 57);
        for i4 in 0..4 {
            pl.generate_box(i4 + 1, i4 + 1, 57 - i4, 56 - i4, i4 + 1, 57 - i4, light(), light(), false);
        }
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn middle_wall(pl: &mut P<'_, '_>, random: &mut dyn Rng) {
    if chunk_intersects(pl, 7, 21, 13, 50) {
        pl.generate_box(7, 0, 21, 13, 0, 50, gray(), gray(), false);
        water_box(pl, 7, 1, 21, 13, 10, 50);
        pl.generate_box(11, 8, 21, 13, 8, 53, gray(), gray(), false);
        for i in 0..4 {
            pl.generate_box(i + 7, i + 5, 21, i + 7, i + 5, 54, light(), light(), false);
        }
        for z in (21..=45).step_by(3) {
            pl.place_block(light(), 12, 9, z);
        }
    }
    if chunk_intersects(pl, 44, 21, 50, 54) {
        pl.generate_box(44, 0, 21, 50, 0, 50, gray(), gray(), false);
        water_box(pl, 44, 1, 21, 50, 10, 50);
        pl.generate_box(44, 8, 21, 46, 8, 53, gray(), gray(), false);
        for i2 in 0..4 {
            pl.generate_box(50 - i2, i2 + 5, 21, 50 - i2, i2 + 5, 54, light(), light(), false);
        }
        for z2 in (21..=45).step_by(3) {
            pl.place_block(light(), 45, 9, z2);
        }
    }
    if chunk_intersects(pl, 8, 44, 49, 54) {
        pl.generate_box(14, 0, 44, 43, 0, 50, gray(), gray(), false);
        water_box(pl, 14, 1, 44, 43, 10, 50);
        for x in (12..=45).step_by(3) {
            pl.place_block(light(), x, 9, 45);
            pl.place_block(light(), x, 9, 52);
            if x == 12 || x == 18 || x == 24 || x == 33 || x == 39 || x == 45 {
                pl.place_block(light(), x, 9, 47);
                pl.place_block(light(), x, 9, 50);
                pl.place_block(light(), x, 10, 45);
                pl.place_block(light(), x, 10, 46);
                pl.place_block(light(), x, 10, 51);
                pl.place_block(light(), x, 10, 52);
                pl.place_block(light(), x, 11, 47);
                pl.place_block(light(), x, 11, 50);
                pl.place_block(light(), x, 12, 48);
                pl.place_block(light(), x, 12, 49);
            }
        }
        for i3 in 0..3 {
            pl.generate_box(8 + i3, 5 + i3, 54, 49 - i3, 5 + i3, 54, gray(), gray(), false);
        }
        pl.generate_box(11, 8, 54, 46, 8, 54, light(), light(), false);
        pl.generate_box(14, 8, 44, 43, 8, 53, gray(), gray(), false);
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn upper_wall(pl: &mut P<'_, '_>, random: &mut dyn Rng) {
    if chunk_intersects(pl, 14, 21, 20, 43) {
        pl.generate_box(14, 0, 21, 20, 0, 43, gray(), gray(), false);
        water_box(pl, 14, 1, 22, 20, 14, 43);
        pl.generate_box(18, 12, 22, 20, 12, 39, gray(), gray(), false);
        pl.generate_box(18, 12, 21, 20, 12, 21, light(), light(), false);
        for i in 0..4 {
            pl.generate_box(i + 14, i + 9, 21, i + 14, i + 9, 43 - i, light(), light(), false);
        }
        for z in (23..=39).step_by(3) {
            pl.place_block(light(), 19, 13, z);
        }
    }
    if chunk_intersects(pl, 37, 21, 43, 43) {
        pl.generate_box(37, 0, 21, 43, 0, 43, gray(), gray(), false);
        water_box(pl, 37, 1, 22, 43, 14, 43);
        pl.generate_box(37, 12, 22, 39, 12, 39, gray(), gray(), false);
        pl.generate_box(37, 12, 21, 39, 12, 21, light(), light(), false);
        for i2 in 0..4 {
            pl.generate_box(43 - i2, i2 + 9, 21, 43 - i2, i2 + 9, 43 - i2, light(), light(), false);
        }
        for z2 in (23..=39).step_by(3) {
            pl.place_block(light(), 38, 13, z2);
        }
    }
    if chunk_intersects(pl, 15, 37, 42, 43) {
        pl.generate_box(21, 0, 37, 36, 0, 43, gray(), gray(), false);
        water_box(pl, 21, 1, 37, 36, 14, 43);
        pl.generate_box(21, 12, 37, 36, 12, 39, gray(), gray(), false);
        for i3 in 0..4 {
            pl.generate_box(15 + i3, i3 + 9, 43 - i3, 42 - i3, i3 + 9, 43 - i3, light(), light(), false);
        }
        for x in (21..=36).step_by(3) {
            pl.place_block(light(), x, 13, 38);
        }
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn entry_room(pl: &mut P<'_, '_>, rooms: &[RoomDef], rd: &RoomDef, random: &mut dyn Rng) {
    pl.generate_box(0, 3, 0, 2, 3, 7, light(), light(), false);
    pl.generate_box(5, 3, 0, 7, 3, 7, light(), light(), false);
    pl.generate_box(0, 2, 0, 1, 2, 7, light(), light(), false);
    pl.generate_box(6, 2, 0, 7, 2, 7, light(), light(), false);
    pl.generate_box(0, 1, 0, 0, 1, 7, light(), light(), false);
    pl.generate_box(7, 1, 0, 7, 1, 7, light(), light(), false);
    pl.generate_box(0, 1, 7, 7, 3, 7, light(), light(), false);
    pl.generate_box(1, 1, 0, 2, 3, 0, light(), light(), false);
    pl.generate_box(5, 1, 0, 6, 3, 0, light(), light(), false);
    if rd.has_opening[NORTH] {
        water_box(pl, 3, 1, 7, 4, 2, 7);
    }
    if rd.has_opening[WEST] {
        water_box(pl, 0, 1, 3, 1, 2, 4);
    }
    if rd.has_opening[EAST] {
        water_box(pl, 6, 1, 3, 7, 2, 4);
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn simple_room(pl: &mut P<'_, '_>, rooms: &[RoomDef], rd: &RoomDef, main_design: i32, random: &mut dyn Rng) {
    if rd.index / 25 > 0 {
        default_floor(pl, 0, 0, rd.has_opening[DOWN]);
    }
    if rd.conn(UP).is_none() {
        box_on_fill_only(pl, 1, 4, 1, 6, 4, 6, gray());
    }
    let centerPillar = !(main_design == 0 || !random.next_bool() || rd.has_opening[DOWN] || rd.has_opening[UP] || rd.count_openings() <= 1);
    if main_design == 0 {
        pl.generate_box(0, 1, 0, 2, 1, 2, light(), light(), false);
        pl.generate_box(0, 3, 0, 2, 3, 2, light(), light(), false);
        pl.generate_box(0, 2, 0, 0, 2, 2, gray(), gray(), false);
        pl.generate_box(1, 2, 0, 2, 2, 0, gray(), gray(), false);
        pl.place_block(lamp(), 1, 2, 1);
        pl.generate_box(5, 1, 0, 7, 1, 2, light(), light(), false);
        pl.generate_box(5, 3, 0, 7, 3, 2, light(), light(), false);
        pl.generate_box(7, 2, 0, 7, 2, 2, gray(), gray(), false);
        pl.generate_box(5, 2, 0, 6, 2, 0, gray(), gray(), false);
        pl.place_block(lamp(), 6, 2, 1);
        pl.generate_box(0, 1, 5, 2, 1, 7, light(), light(), false);
        pl.generate_box(0, 3, 5, 2, 3, 7, light(), light(), false);
        pl.generate_box(0, 2, 5, 0, 2, 7, gray(), gray(), false);
        pl.generate_box(1, 2, 7, 2, 2, 7, gray(), gray(), false);
        pl.place_block(lamp(), 1, 2, 6);
        pl.generate_box(5, 1, 5, 7, 1, 7, light(), light(), false);
        pl.generate_box(5, 3, 5, 7, 3, 7, light(), light(), false);
        pl.generate_box(7, 2, 5, 7, 2, 7, gray(), gray(), false);
        pl.generate_box(5, 2, 7, 6, 2, 7, gray(), gray(), false);
        pl.place_block(lamp(), 6, 2, 6);
        if rd.has_opening[SOUTH] {
            pl.generate_box(3, 3, 0, 4, 3, 0, light(), light(), false);
        } else {
            pl.generate_box(3, 3, 0, 4, 3, 1, light(), light(), false);
            pl.generate_box(3, 2, 0, 4, 2, 0, gray(), gray(), false);
            pl.generate_box(3, 1, 0, 4, 1, 1, light(), light(), false);
        }
        if rd.has_opening[NORTH] {
            pl.generate_box(3, 3, 7, 4, 3, 7, light(), light(), false);
        } else {
            pl.generate_box(3, 3, 6, 4, 3, 7, light(), light(), false);
            pl.generate_box(3, 2, 7, 4, 2, 7, gray(), gray(), false);
            pl.generate_box(3, 1, 6, 4, 1, 7, light(), light(), false);
        }
        if rd.has_opening[WEST] {
            pl.generate_box(0, 3, 3, 0, 3, 4, light(), light(), false);
        } else {
            pl.generate_box(0, 3, 3, 1, 3, 4, light(), light(), false);
            pl.generate_box(0, 2, 3, 0, 2, 4, gray(), gray(), false);
            pl.generate_box(0, 1, 3, 1, 1, 4, light(), light(), false);
        }
        if rd.has_opening[EAST] {
            pl.generate_box(7, 3, 3, 7, 3, 4, light(), light(), false);
        } else {
            pl.generate_box(6, 3, 3, 7, 3, 4, light(), light(), false);
            pl.generate_box(7, 2, 3, 7, 2, 4, gray(), gray(), false);
            pl.generate_box(6, 1, 3, 7, 1, 4, light(), light(), false);
        }
    } else if main_design == 1 {
        pl.generate_box(2, 1, 2, 2, 3, 2, light(), light(), false);
        pl.generate_box(2, 1, 5, 2, 3, 5, light(), light(), false);
        pl.generate_box(5, 1, 5, 5, 3, 5, light(), light(), false);
        pl.generate_box(5, 1, 2, 5, 3, 2, light(), light(), false);
        pl.place_block(lamp(), 2, 2, 2);
        pl.place_block(lamp(), 2, 2, 5);
        pl.place_block(lamp(), 5, 2, 5);
        pl.place_block(lamp(), 5, 2, 2);
        pl.generate_box(0, 1, 0, 1, 3, 0, light(), light(), false);
        pl.generate_box(0, 1, 1, 0, 3, 1, light(), light(), false);
        pl.generate_box(0, 1, 7, 1, 3, 7, light(), light(), false);
        pl.generate_box(0, 1, 6, 0, 3, 6, light(), light(), false);
        pl.generate_box(6, 1, 7, 7, 3, 7, light(), light(), false);
        pl.generate_box(7, 1, 6, 7, 3, 6, light(), light(), false);
        pl.generate_box(6, 1, 0, 7, 3, 0, light(), light(), false);
        pl.generate_box(7, 1, 1, 7, 3, 1, light(), light(), false);
        pl.place_block(gray(), 1, 2, 0);
        pl.place_block(gray(), 0, 2, 1);
        pl.place_block(gray(), 1, 2, 7);
        pl.place_block(gray(), 0, 2, 6);
        pl.place_block(gray(), 6, 2, 7);
        pl.place_block(gray(), 7, 2, 6);
        pl.place_block(gray(), 6, 2, 0);
        pl.place_block(gray(), 7, 2, 1);
        if !rd.has_opening[SOUTH] {
            pl.generate_box(1, 3, 0, 6, 3, 0, light(), light(), false);
            pl.generate_box(1, 2, 0, 6, 2, 0, gray(), gray(), false);
            pl.generate_box(1, 1, 0, 6, 1, 0, light(), light(), false);
        }
        if !rd.has_opening[NORTH] {
            pl.generate_box(1, 3, 7, 6, 3, 7, light(), light(), false);
            pl.generate_box(1, 2, 7, 6, 2, 7, gray(), gray(), false);
            pl.generate_box(1, 1, 7, 6, 1, 7, light(), light(), false);
        }
        if !rd.has_opening[WEST] {
            pl.generate_box(0, 3, 1, 0, 3, 6, light(), light(), false);
            pl.generate_box(0, 2, 1, 0, 2, 6, gray(), gray(), false);
            pl.generate_box(0, 1, 1, 0, 1, 6, light(), light(), false);
        }
        if !rd.has_opening[EAST] {
            pl.generate_box(7, 3, 1, 7, 3, 6, light(), light(), false);
            pl.generate_box(7, 2, 1, 7, 2, 6, gray(), gray(), false);
            pl.generate_box(7, 1, 1, 7, 1, 6, light(), light(), false);
        }
    } else if main_design == 2 {
        pl.generate_box(0, 1, 0, 0, 1, 7, light(), light(), false);
        pl.generate_box(7, 1, 0, 7, 1, 7, light(), light(), false);
        pl.generate_box(1, 1, 0, 6, 1, 0, light(), light(), false);
        pl.generate_box(1, 1, 7, 6, 1, 7, light(), light(), false);
        pl.generate_box(0, 2, 0, 0, 2, 7, black(), black(), false);
        pl.generate_box(7, 2, 0, 7, 2, 7, black(), black(), false);
        pl.generate_box(1, 2, 0, 6, 2, 0, black(), black(), false);
        pl.generate_box(1, 2, 7, 6, 2, 7, black(), black(), false);
        pl.generate_box(0, 3, 0, 0, 3, 7, light(), light(), false);
        pl.generate_box(7, 3, 0, 7, 3, 7, light(), light(), false);
        pl.generate_box(1, 3, 0, 6, 3, 0, light(), light(), false);
        pl.generate_box(1, 3, 7, 6, 3, 7, light(), light(), false);
        pl.generate_box(0, 1, 3, 0, 2, 4, black(), black(), false);
        pl.generate_box(7, 1, 3, 7, 2, 4, black(), black(), false);
        pl.generate_box(3, 1, 0, 4, 2, 0, black(), black(), false);
        pl.generate_box(3, 1, 7, 4, 2, 7, black(), black(), false);
        if rd.has_opening[SOUTH] {
            water_box(pl, 3, 1, 0, 4, 2, 0);
        }
        if rd.has_opening[NORTH] {
            water_box(pl, 3, 1, 7, 4, 2, 7);
        }
        if rd.has_opening[WEST] {
            water_box(pl, 0, 1, 3, 0, 2, 4);
        }
        if rd.has_opening[EAST] {
            water_box(pl, 7, 1, 3, 7, 2, 4);
        }
    }
    if centerPillar {
        pl.generate_box(3, 1, 3, 4, 1, 4, light(), light(), false);
        pl.generate_box(3, 2, 3, 4, 2, 4, gray(), gray(), false);
        pl.generate_box(3, 3, 3, 4, 3, 4, light(), light(), false);
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn simple_top_room(pl: &mut P<'_, '_>, rooms: &[RoomDef], rd: &RoomDef, random: &mut dyn Rng) {
    if rd.index / 25 > 0 {
        default_floor(pl, 0, 0, rd.has_opening[DOWN]);
    }
    if rd.conn(UP).is_none() {
        box_on_fill_only(pl, 1, 4, 1, 6, 4, 6, gray());
    }
    for x in 1..=6 {
        for z in 1..=6 {
            if random.next_int_bound(3) != 0 {
                let y0 = 2 + if random.next_int_bound(4) == 0 { 0 } else { 1 };
                let mut wetSponge = ds("minecraft:wet_sponge");
                pl.generate_box(x, y0, z, x, 3, z, wetSponge, wetSponge, false);
            }
        }
    }
    pl.generate_box(0, 1, 0, 0, 1, 7, light(), light(), false);
    pl.generate_box(7, 1, 0, 7, 1, 7, light(), light(), false);
    pl.generate_box(1, 1, 0, 6, 1, 0, light(), light(), false);
    pl.generate_box(1, 1, 7, 6, 1, 7, light(), light(), false);
    pl.generate_box(0, 2, 0, 0, 2, 7, black(), black(), false);
    pl.generate_box(7, 2, 0, 7, 2, 7, black(), black(), false);
    pl.generate_box(1, 2, 0, 6, 2, 0, black(), black(), false);
    pl.generate_box(1, 2, 7, 6, 2, 7, black(), black(), false);
    pl.generate_box(0, 3, 0, 0, 3, 7, light(), light(), false);
    pl.generate_box(7, 3, 0, 7, 3, 7, light(), light(), false);
    pl.generate_box(1, 3, 0, 6, 3, 0, light(), light(), false);
    pl.generate_box(1, 3, 7, 6, 3, 7, light(), light(), false);
    pl.generate_box(0, 1, 3, 0, 2, 4, black(), black(), false);
    pl.generate_box(7, 1, 3, 7, 2, 4, black(), black(), false);
    pl.generate_box(3, 1, 0, 4, 2, 0, black(), black(), false);
    pl.generate_box(3, 1, 7, 4, 2, 7, black(), black(), false);
    if rd.has_opening[SOUTH] {
        water_box(pl, 3, 1, 0, 4, 2, 0);
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn double_y_room(pl: &mut P<'_, '_>, rooms: &[RoomDef], rd: &RoomDef, random: &mut dyn Rng) {
    if rd.index / 25 > 0 {
        default_floor(pl, 0, 0, rd.has_opening[DOWN]);
    }
    let above = rd.link(rooms, UP);
    if above.conn(UP).is_none() {
        box_on_fill_only(pl, 1, 8, 1, 6, 8, 6, gray());
    }
    pl.generate_box(0, 4, 0, 0, 4, 7, light(), light(), false);
    pl.generate_box(7, 4, 0, 7, 4, 7, light(), light(), false);
    pl.generate_box(1, 4, 0, 6, 4, 0, light(), light(), false);
    pl.generate_box(1, 4, 7, 6, 4, 7, light(), light(), false);
    pl.generate_box(2, 4, 1, 2, 4, 2, light(), light(), false);
    pl.generate_box(1, 4, 2, 1, 4, 2, light(), light(), false);
    pl.generate_box(5, 4, 1, 5, 4, 2, light(), light(), false);
    pl.generate_box(6, 4, 2, 6, 4, 2, light(), light(), false);
    pl.generate_box(2, 4, 5, 2, 4, 6, light(), light(), false);
    pl.generate_box(1, 4, 5, 1, 4, 5, light(), light(), false);
    pl.generate_box(5, 4, 5, 5, 4, 6, light(), light(), false);
    pl.generate_box(6, 4, 5, 6, 4, 5, light(), light(), false);
    let mut definition = rd;
    for y in (1..=5).step_by(4) {
        if definition.has_opening[SOUTH] {
            pl.generate_box(2, y, 0, 2, y + 2, 0, light(), light(), false);
            pl.generate_box(5, y, 0, 5, y + 2, 0, light(), light(), false);
            pl.generate_box(3, y + 2, 0, 4, y + 2, 0, light(), light(), false);
        } else {
            pl.generate_box(0, y, 0, 7, y + 2, 0, light(), light(), false);
            pl.generate_box(0, y + 1, 0, 7, y + 1, 0, gray(), gray(), false);
        }
        if definition.has_opening[NORTH] {
            pl.generate_box(2, y, 7, 2, y + 2, 7, light(), light(), false);
            pl.generate_box(5, y, 7, 5, y + 2, 7, light(), light(), false);
            pl.generate_box(3, y + 2, 7, 4, y + 2, 7, light(), light(), false);
        } else {
            pl.generate_box(0, y, 7, 7, y + 2, 7, light(), light(), false);
            pl.generate_box(0, y + 1, 7, 7, y + 1, 7, gray(), gray(), false);
        }
        if definition.has_opening[WEST] {
            pl.generate_box(0, y, 2, 0, y + 2, 2, light(), light(), false);
            pl.generate_box(0, y, 5, 0, y + 2, 5, light(), light(), false);
            pl.generate_box(0, y + 2, 3, 0, y + 2, 4, light(), light(), false);
        } else {
            pl.generate_box(0, y, 0, 0, y + 2, 7, light(), light(), false);
            pl.generate_box(0, y + 1, 0, 0, y + 1, 7, gray(), gray(), false);
        }
        if definition.has_opening[EAST] {
            pl.generate_box(7, y, 2, 7, y + 2, 2, light(), light(), false);
            pl.generate_box(7, y, 5, 7, y + 2, 5, light(), light(), false);
            pl.generate_box(7, y + 2, 3, 7, y + 2, 4, light(), light(), false);
        } else {
            pl.generate_box(7, y, 0, 7, y + 2, 7, light(), light(), false);
            pl.generate_box(7, y + 1, 0, 7, y + 1, 7, gray(), gray(), false);
        }
        definition = above;
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn double_x_room(pl: &mut P<'_, '_>, rooms: &[RoomDef], rd: &RoomDef, random: &mut dyn Rng) {
    let east = rd.link(rooms, EAST);
    let mut west = rd;
    if rd.index / 25 > 0 {
        default_floor(pl, 8, 0, east.has_opening[DOWN]);
        default_floor(pl, 0, 0, west.has_opening[DOWN]);
    }
    if west.conn(UP).is_none() {
        box_on_fill_only(pl, 1, 4, 1, 7, 4, 6, gray());
    }
    if east.conn(UP).is_none() {
        box_on_fill_only(pl, 8, 4, 1, 14, 4, 6, gray());
    }
    pl.generate_box(0, 3, 0, 0, 3, 7, light(), light(), false);
    pl.generate_box(15, 3, 0, 15, 3, 7, light(), light(), false);
    pl.generate_box(1, 3, 0, 15, 3, 0, light(), light(), false);
    pl.generate_box(1, 3, 7, 14, 3, 7, light(), light(), false);
    pl.generate_box(0, 2, 0, 0, 2, 7, gray(), gray(), false);
    pl.generate_box(15, 2, 0, 15, 2, 7, gray(), gray(), false);
    pl.generate_box(1, 2, 0, 15, 2, 0, gray(), gray(), false);
    pl.generate_box(1, 2, 7, 14, 2, 7, gray(), gray(), false);
    pl.generate_box(0, 1, 0, 0, 1, 7, light(), light(), false);
    pl.generate_box(15, 1, 0, 15, 1, 7, light(), light(), false);
    pl.generate_box(1, 1, 0, 15, 1, 0, light(), light(), false);
    pl.generate_box(1, 1, 7, 14, 1, 7, light(), light(), false);
    pl.generate_box(5, 1, 0, 10, 1, 4, light(), light(), false);
    pl.generate_box(6, 2, 0, 9, 2, 3, gray(), gray(), false);
    pl.generate_box(5, 3, 0, 10, 3, 4, light(), light(), false);
    pl.place_block(lamp(), 6, 2, 3);
    pl.place_block(lamp(), 9, 2, 3);
    if west.has_opening[SOUTH] {
        water_box(pl, 3, 1, 0, 4, 2, 0);
    }
    if west.has_opening[NORTH] {
        water_box(pl, 3, 1, 7, 4, 2, 7);
    }
    if west.has_opening[WEST] {
        water_box(pl, 0, 1, 3, 0, 2, 4);
    }
    if east.has_opening[SOUTH] {
        water_box(pl, 11, 1, 0, 12, 2, 0);
    }
    if east.has_opening[NORTH] {
        water_box(pl, 11, 1, 7, 12, 2, 7);
    }
    if east.has_opening[EAST] {
        water_box(pl, 15, 1, 3, 15, 2, 4);
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn double_z_room(pl: &mut P<'_, '_>, rooms: &[RoomDef], rd: &RoomDef, random: &mut dyn Rng) {
    let north = rd.link(rooms, NORTH);
    let mut south = rd;
    if rd.index / 25 > 0 {
        default_floor(pl, 0, 8, north.has_opening[DOWN]);
        default_floor(pl, 0, 0, south.has_opening[DOWN]);
    }
    if south.conn(UP).is_none() {
        box_on_fill_only(pl, 1, 4, 1, 6, 4, 7, gray());
    }
    if north.conn(UP).is_none() {
        box_on_fill_only(pl, 1, 4, 8, 6, 4, 14, gray());
    }
    pl.generate_box(0, 3, 0, 0, 3, 15, light(), light(), false);
    pl.generate_box(7, 3, 0, 7, 3, 15, light(), light(), false);
    pl.generate_box(1, 3, 0, 7, 3, 0, light(), light(), false);
    pl.generate_box(1, 3, 15, 6, 3, 15, light(), light(), false);
    pl.generate_box(0, 2, 0, 0, 2, 15, gray(), gray(), false);
    pl.generate_box(7, 2, 0, 7, 2, 15, gray(), gray(), false);
    pl.generate_box(1, 2, 0, 7, 2, 0, gray(), gray(), false);
    pl.generate_box(1, 2, 15, 6, 2, 15, gray(), gray(), false);
    pl.generate_box(0, 1, 0, 0, 1, 15, light(), light(), false);
    pl.generate_box(7, 1, 0, 7, 1, 15, light(), light(), false);
    pl.generate_box(1, 1, 0, 7, 1, 0, light(), light(), false);
    pl.generate_box(1, 1, 15, 6, 1, 15, light(), light(), false);
    pl.generate_box(1, 1, 1, 1, 1, 2, light(), light(), false);
    pl.generate_box(6, 1, 1, 6, 1, 2, light(), light(), false);
    pl.generate_box(1, 3, 1, 1, 3, 2, light(), light(), false);
    pl.generate_box(6, 3, 1, 6, 3, 2, light(), light(), false);
    pl.generate_box(1, 1, 13, 1, 1, 14, light(), light(), false);
    pl.generate_box(6, 1, 13, 6, 1, 14, light(), light(), false);
    pl.generate_box(1, 3, 13, 1, 3, 14, light(), light(), false);
    pl.generate_box(6, 3, 13, 6, 3, 14, light(), light(), false);
    pl.generate_box(2, 1, 6, 2, 3, 6, light(), light(), false);
    pl.generate_box(5, 1, 6, 5, 3, 6, light(), light(), false);
    pl.generate_box(2, 1, 9, 2, 3, 9, light(), light(), false);
    pl.generate_box(5, 1, 9, 5, 3, 9, light(), light(), false);
    pl.generate_box(3, 2, 6, 4, 2, 6, light(), light(), false);
    pl.generate_box(3, 2, 9, 4, 2, 9, light(), light(), false);
    pl.generate_box(2, 2, 7, 2, 2, 8, light(), light(), false);
    pl.generate_box(5, 2, 7, 5, 2, 8, light(), light(), false);
    pl.place_block(lamp(), 2, 2, 5);
    pl.place_block(lamp(), 5, 2, 5);
    pl.place_block(lamp(), 2, 2, 10);
    pl.place_block(lamp(), 5, 2, 10);
    pl.place_block(light(), 2, 3, 5);
    pl.place_block(light(), 5, 3, 5);
    pl.place_block(light(), 2, 3, 10);
    pl.place_block(light(), 5, 3, 10);
    if south.has_opening[SOUTH] {
        water_box(pl, 3, 1, 0, 4, 2, 0);
    }
    if south.has_opening[EAST] {
        water_box(pl, 7, 1, 3, 7, 2, 4);
    }
    if south.has_opening[WEST] {
        water_box(pl, 0, 1, 3, 0, 2, 4);
    }
    if north.has_opening[NORTH] {
        water_box(pl, 3, 1, 15, 4, 2, 15);
    }
    if north.has_opening[WEST] {
        water_box(pl, 0, 1, 11, 0, 2, 12);
    }
    if north.has_opening[EAST] {
        water_box(pl, 7, 1, 11, 7, 2, 12);
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn double_xy_room(pl: &mut P<'_, '_>, rooms: &[RoomDef], rd: &RoomDef, random: &mut dyn Rng) {
    let east = rd.link(rooms, EAST);
    let mut west = rd;
    let westUp = west.link(rooms, UP);
    let eastUp = east.link(rooms, UP);
    if rd.index / 25 > 0 {
        default_floor(pl, 8, 0, east.has_opening[DOWN]);
        default_floor(pl, 0, 0, west.has_opening[DOWN]);
    }
    if westUp.conn(UP).is_none() {
        box_on_fill_only(pl, 1, 8, 1, 7, 8, 6, gray());
    }
    if eastUp.conn(UP).is_none() {
        box_on_fill_only(pl, 8, 8, 1, 14, 8, 6, gray());
    }
    for y in 1..=7 {
        let mut block = light();
        if y == 2 || y == 6 {
            block = gray();
        }
        pl.generate_box(0, y, 0, 0, y, 7, block, block, false);
        pl.generate_box(15, y, 0, 15, y, 7, block, block, false);
        pl.generate_box(1, y, 0, 15, y, 0, block, block, false);
        pl.generate_box(1, y, 7, 14, y, 7, block, block, false);
    }
    pl.generate_box(2, 1, 3, 2, 7, 4, light(), light(), false);
    pl.generate_box(3, 1, 2, 4, 7, 2, light(), light(), false);
    pl.generate_box(3, 1, 5, 4, 7, 5, light(), light(), false);
    pl.generate_box(13, 1, 3, 13, 7, 4, light(), light(), false);
    pl.generate_box(11, 1, 2, 12, 7, 2, light(), light(), false);
    pl.generate_box(11, 1, 5, 12, 7, 5, light(), light(), false);
    pl.generate_box(5, 1, 3, 5, 3, 4, light(), light(), false);
    pl.generate_box(10, 1, 3, 10, 3, 4, light(), light(), false);
    pl.generate_box(5, 7, 2, 10, 7, 5, light(), light(), false);
    pl.generate_box(5, 5, 2, 5, 7, 2, light(), light(), false);
    pl.generate_box(10, 5, 2, 10, 7, 2, light(), light(), false);
    pl.generate_box(5, 5, 5, 5, 7, 5, light(), light(), false);
    pl.generate_box(10, 5, 5, 10, 7, 5, light(), light(), false);
    pl.place_block(light(), 6, 6, 2);
    pl.place_block(light(), 9, 6, 2);
    pl.place_block(light(), 6, 6, 5);
    pl.place_block(light(), 9, 6, 5);
    pl.generate_box(5, 4, 3, 6, 4, 4, light(), light(), false);
    pl.generate_box(9, 4, 3, 10, 4, 4, light(), light(), false);
    pl.place_block(lamp(), 5, 4, 2);
    pl.place_block(lamp(), 5, 4, 5);
    pl.place_block(lamp(), 10, 4, 2);
    pl.place_block(lamp(), 10, 4, 5);
    if west.has_opening[SOUTH] {
        water_box(pl, 3, 1, 0, 4, 2, 0);
    }
    if west.has_opening[NORTH] {
        water_box(pl, 3, 1, 7, 4, 2, 7);
    }
    if west.has_opening[WEST] {
        water_box(pl, 0, 1, 3, 0, 2, 4);
    }
    if east.has_opening[SOUTH] {
        water_box(pl, 11, 1, 0, 12, 2, 0);
    }
    if east.has_opening[NORTH] {
        water_box(pl, 11, 1, 7, 12, 2, 7);
    }
    if east.has_opening[EAST] {
        water_box(pl, 15, 1, 3, 15, 2, 4);
    }
    if westUp.has_opening[SOUTH] {
        water_box(pl, 3, 5, 0, 4, 6, 0);
    }
    if westUp.has_opening[NORTH] {
        water_box(pl, 3, 5, 7, 4, 6, 7);
    }
    if westUp.has_opening[WEST] {
        water_box(pl, 0, 5, 3, 0, 6, 4);
    }
    if eastUp.has_opening[SOUTH] {
        water_box(pl, 11, 5, 0, 12, 6, 0);
    }
    if eastUp.has_opening[NORTH] {
        water_box(pl, 11, 5, 7, 12, 6, 7);
    }
    if eastUp.has_opening[EAST] {
        water_box(pl, 15, 5, 3, 15, 6, 4);
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn double_yz_room(pl: &mut P<'_, '_>, rooms: &[RoomDef], rd: &RoomDef, random: &mut dyn Rng) {
    let north = rd.link(rooms, NORTH);
    let mut south = rd;
    let northUp = north.link(rooms, UP);
    let southUp = south.link(rooms, UP);
    if rd.index / 25 > 0 {
        default_floor(pl, 0, 8, north.has_opening[DOWN]);
        default_floor(pl, 0, 0, south.has_opening[DOWN]);
    }
    if southUp.conn(UP).is_none() {
        box_on_fill_only(pl, 1, 8, 1, 6, 8, 7, gray());
    }
    if northUp.conn(UP).is_none() {
        box_on_fill_only(pl, 1, 8, 8, 6, 8, 14, gray());
    }
    for y in 1..=7 {
        let mut block = light();
        if y == 2 || y == 6 {
            block = gray();
        }
        pl.generate_box(0, y, 0, 0, y, 15, block, block, false);
        pl.generate_box(7, y, 0, 7, y, 15, block, block, false);
        pl.generate_box(1, y, 0, 6, y, 0, block, block, false);
        pl.generate_box(1, y, 15, 6, y, 15, block, block, false);
    }
    for y2 in 1..=7 {
        let mut block2 = black();
        if y2 == 2 || y2 == 6 {
            block2 = lamp();
        }
        pl.generate_box(3, y2, 7, 4, y2, 8, block2, block2, false);
    }
    if south.has_opening[SOUTH] {
        water_box(pl, 3, 1, 0, 4, 2, 0);
    }
    if south.has_opening[EAST] {
        water_box(pl, 7, 1, 3, 7, 2, 4);
    }
    if south.has_opening[WEST] {
        water_box(pl, 0, 1, 3, 0, 2, 4);
    }
    if north.has_opening[NORTH] {
        water_box(pl, 3, 1, 15, 4, 2, 15);
    }
    if north.has_opening[WEST] {
        water_box(pl, 0, 1, 11, 0, 2, 12);
    }
    if north.has_opening[EAST] {
        water_box(pl, 7, 1, 11, 7, 2, 12);
    }
    if southUp.has_opening[SOUTH] {
        water_box(pl, 3, 5, 0, 4, 6, 0);
    }
    if southUp.has_opening[EAST] {
        water_box(pl, 7, 5, 3, 7, 6, 4);
        pl.generate_box(5, 4, 2, 6, 4, 5, light(), light(), false);
        pl.generate_box(6, 1, 2, 6, 3, 2, light(), light(), false);
        pl.generate_box(6, 1, 5, 6, 3, 5, light(), light(), false);
    }
    if southUp.has_opening[WEST] {
        water_box(pl, 0, 5, 3, 0, 6, 4);
        pl.generate_box(1, 4, 2, 2, 4, 5, light(), light(), false);
        pl.generate_box(1, 1, 2, 1, 3, 2, light(), light(), false);
        pl.generate_box(1, 1, 5, 1, 3, 5, light(), light(), false);
    }
    if northUp.has_opening[NORTH] {
        water_box(pl, 3, 5, 15, 4, 6, 15);
    }
    if northUp.has_opening[WEST] {
        water_box(pl, 0, 5, 11, 0, 6, 12);
        pl.generate_box(1, 4, 10, 2, 4, 13, light(), light(), false);
        pl.generate_box(1, 1, 10, 1, 3, 10, light(), light(), false);
        pl.generate_box(1, 1, 13, 1, 3, 13, light(), light(), false);
    }
    if northUp.has_opening[EAST] {
        water_box(pl, 7, 5, 11, 7, 6, 12);
        pl.generate_box(5, 4, 10, 6, 4, 13, light(), light(), false);
        pl.generate_box(6, 1, 10, 6, 3, 10, light(), light(), false);
        pl.generate_box(6, 1, 13, 6, 3, 13, light(), light(), false);
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn core_room(pl: &mut P<'_, '_>, rooms: &[RoomDef], rd: &RoomDef, random: &mut dyn Rng) {
    box_on_fill_only(pl, 1, 8, 0, 14, 8, 14, gray());
    let mut block = light();
    pl.generate_box(0, 7, 0, 0, 7, 15, block, block, false);
    pl.generate_box(15, 7, 0, 15, 7, 15, block, block, false);
    pl.generate_box(1, 7, 0, 15, 7, 0, block, block, false);
    pl.generate_box(1, 7, 15, 14, 7, 15, block, block, false);
    for y in 1..=6 {
        let mut block2 = light();
        if y == 2 || y == 6 {
            block2 = gray();
        }
        for x in (0..=15).step_by(15) {
            pl.generate_box(x, y, 0, x, y, 1, block2, block2, false);
            pl.generate_box(x, y, 6, x, y, 9, block2, block2, false);
            pl.generate_box(x, y, 14, x, y, 15, block2, block2, false);
        }
        pl.generate_box(1, y, 0, 1, y, 0, block2, block2, false);
        pl.generate_box(6, y, 0, 9, y, 0, block2, block2, false);
        pl.generate_box(14, y, 0, 14, y, 0, block2, block2, false);
        pl.generate_box(1, y, 15, 14, y, 15, block2, block2, false);
    }
    pl.generate_box(6, 3, 6, 9, 6, 9, black(), black(), false);
    pl.generate_box(7, 4, 7, 8, 5, 8, ds("minecraft:gold_block"), ds("minecraft:gold_block"), false);
    for y2 in (3..=6).step_by(3) {
        for x2 in (6..=9).step_by(3) {
            pl.place_block(lamp(), x2, y2, 6);
            pl.place_block(lamp(), x2, y2, 9);
        }
    }
    pl.generate_box(5, 1, 6, 5, 2, 6, light(), light(), false);
    pl.generate_box(5, 1, 9, 5, 2, 9, light(), light(), false);
    pl.generate_box(10, 1, 6, 10, 2, 6, light(), light(), false);
    pl.generate_box(10, 1, 9, 10, 2, 9, light(), light(), false);
    pl.generate_box(6, 1, 5, 6, 2, 5, light(), light(), false);
    pl.generate_box(9, 1, 5, 9, 2, 5, light(), light(), false);
    pl.generate_box(6, 1, 10, 6, 2, 10, light(), light(), false);
    pl.generate_box(9, 1, 10, 9, 2, 10, light(), light(), false);
    pl.generate_box(5, 2, 5, 5, 6, 5, light(), light(), false);
    pl.generate_box(5, 2, 10, 5, 6, 10, light(), light(), false);
    pl.generate_box(10, 2, 5, 10, 6, 5, light(), light(), false);
    pl.generate_box(10, 2, 10, 10, 6, 10, light(), light(), false);
    pl.generate_box(5, 7, 1, 5, 7, 6, light(), light(), false);
    pl.generate_box(10, 7, 1, 10, 7, 6, light(), light(), false);
    pl.generate_box(5, 7, 9, 5, 7, 14, light(), light(), false);
    pl.generate_box(10, 7, 9, 10, 7, 14, light(), light(), false);
    pl.generate_box(1, 7, 5, 6, 7, 5, light(), light(), false);
    pl.generate_box(1, 7, 10, 6, 7, 10, light(), light(), false);
    pl.generate_box(9, 7, 5, 14, 7, 5, light(), light(), false);
    pl.generate_box(9, 7, 10, 14, 7, 10, light(), light(), false);
    pl.generate_box(2, 1, 2, 2, 1, 3, light(), light(), false);
    pl.generate_box(3, 1, 2, 3, 1, 2, light(), light(), false);
    pl.generate_box(13, 1, 2, 13, 1, 3, light(), light(), false);
    pl.generate_box(12, 1, 2, 12, 1, 2, light(), light(), false);
    pl.generate_box(2, 1, 12, 2, 1, 13, light(), light(), false);
    pl.generate_box(3, 1, 13, 3, 1, 13, light(), light(), false);
    pl.generate_box(13, 1, 12, 13, 1, 13, light(), light(), false);
    pl.generate_box(12, 1, 13, 12, 1, 13, light(), light(), false);
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn wing_room(pl: &mut P<'_, '_>, main_design: i32, random: &mut dyn Rng) {
    if main_design == 0 {
        for i in 0..4 {
            pl.generate_box(10 - i, 3 - i, 20 - i, 12 + i, 3 - i, 20, light(), light(), false);
        }
        pl.generate_box(7, 0, 6, 15, 0, 16, light(), light(), false);
        pl.generate_box(6, 0, 6, 6, 3, 20, light(), light(), false);
        pl.generate_box(16, 0, 6, 16, 3, 20, light(), light(), false);
        pl.generate_box(7, 1, 7, 7, 1, 20, light(), light(), false);
        pl.generate_box(15, 1, 7, 15, 1, 20, light(), light(), false);
        pl.generate_box(7, 1, 6, 9, 3, 6, light(), light(), false);
        pl.generate_box(13, 1, 6, 15, 3, 6, light(), light(), false);
        pl.generate_box(8, 1, 7, 9, 1, 7, light(), light(), false);
        pl.generate_box(13, 1, 7, 14, 1, 7, light(), light(), false);
        pl.generate_box(9, 0, 5, 13, 0, 5, light(), light(), false);
        pl.generate_box(10, 0, 7, 12, 0, 7, black(), black(), false);
        pl.generate_box(8, 0, 10, 8, 0, 12, black(), black(), false);
        pl.generate_box(14, 0, 10, 14, 0, 12, black(), black(), false);
        for z in (7..=18).rev().step_by(3) {
            pl.place_block(lamp(), 6, 3, z);
            pl.place_block(lamp(), 16, 3, z);
        }
        pl.place_block(lamp(), 10, 0, 10);
        pl.place_block(lamp(), 12, 0, 10);
        pl.place_block(lamp(), 10, 0, 12);
        pl.place_block(lamp(), 12, 0, 12);
        pl.place_block(lamp(), 8, 3, 6);
        pl.place_block(lamp(), 14, 3, 6);
        pl.place_block(light(), 4, 2, 4);
        pl.place_block(lamp(), 4, 1, 4);
        pl.place_block(light(), 4, 0, 4);
        pl.place_block(light(), 18, 2, 4);
        pl.place_block(lamp(), 18, 1, 4);
        pl.place_block(light(), 18, 0, 4);
        pl.place_block(light(), 4, 2, 18);
        pl.place_block(lamp(), 4, 1, 18);
        pl.place_block(light(), 4, 0, 18);
        pl.place_block(light(), 18, 2, 18);
        pl.place_block(lamp(), 18, 1, 18);
        pl.place_block(light(), 18, 0, 18);
        pl.place_block(light(), 9, 7, 20);
        pl.place_block(light(), 13, 7, 20);
        pl.generate_box(6, 0, 21, 7, 4, 21, light(), light(), false);
        pl.generate_box(15, 0, 21, 16, 4, 21, light(), light(), false);
        spawn_elder(pl, 11, 2, 16);
        return;
    }
    if main_design == 1 {
        pl.generate_box(9, 3, 18, 13, 3, 20, light(), light(), false);
        pl.generate_box(9, 0, 18, 9, 2, 18, light(), light(), false);
        pl.generate_box(13, 0, 18, 13, 2, 18, light(), light(), false);
        let mut x = 9;
        for i2 in 0..2 {
            pl.place_block(light(), x, 6, 20);
            pl.place_block(lamp(), x, 5, 20);
            pl.place_block(light(), x, 4, 20);
            x = 13;
        }
        pl.generate_box(7, 3, 7, 15, 3, 14, light(), light(), false);
        let mut x2 = 10;
        for i3 in 0..2 {
            pl.generate_box(x2, 0, 10, x2, 6, 10, light(), light(), false);
            pl.generate_box(x2, 0, 12, x2, 6, 12, light(), light(), false);
            pl.place_block(lamp(), x2, 0, 10);
            pl.place_block(lamp(), x2, 0, 12);
            pl.place_block(lamp(), x2, 4, 10);
            pl.place_block(lamp(), x2, 4, 12);
            x2 = 12;
        }
        let mut x3 = 8;
        for i4 in 0..2 {
            pl.generate_box(x3, 0, 7, x3, 2, 7, light(), light(), false);
            pl.generate_box(x3, 0, 14, x3, 2, 14, light(), light(), false);
            x3 = 14;
        }
        pl.generate_box(8, 3, 8, 8, 3, 13, black(), black(), false);
        pl.generate_box(14, 3, 8, 14, 3, 13, black(), black(), false);
        spawn_elder(pl, 11, 5, 13);
    }
}

#[allow(unused_variables, unused_mut, unused_parens, non_snake_case, clippy::all)]
fn penthouse(pl: &mut P<'_, '_>, random: &mut dyn Rng) {
    pl.generate_box(2, -1, 2, 11, -1, 11, light(), light(), false);
    pl.generate_box(0, -1, 0, 1, -1, 11, gray(), gray(), false);
    pl.generate_box(12, -1, 0, 13, -1, 11, gray(), gray(), false);
    pl.generate_box(2, -1, 0, 11, -1, 1, gray(), gray(), false);
    pl.generate_box(2, -1, 12, 11, -1, 13, gray(), gray(), false);
    pl.generate_box(0, 0, 0, 0, 0, 13, light(), light(), false);
    pl.generate_box(13, 0, 0, 13, 0, 13, light(), light(), false);
    pl.generate_box(1, 0, 0, 12, 0, 0, light(), light(), false);
    pl.generate_box(1, 0, 13, 12, 0, 13, light(), light(), false);
    for i in (2..=11).step_by(3) {
        pl.place_block(lamp(), 0, 0, i);
        pl.place_block(lamp(), 13, 0, i);
        pl.place_block(lamp(), i, 0, 0);
    }
    pl.generate_box(2, 0, 3, 4, 0, 9, light(), light(), false);
    pl.generate_box(9, 0, 3, 11, 0, 9, light(), light(), false);
    pl.generate_box(4, 0, 9, 9, 0, 11, light(), light(), false);
    pl.place_block(light(), 5, 0, 8);
    pl.place_block(light(), 8, 0, 8);
    pl.place_block(light(), 10, 0, 10);
    pl.place_block(light(), 3, 0, 10);
    pl.generate_box(3, 0, 3, 3, 0, 7, black(), black(), false);
    pl.generate_box(10, 0, 3, 10, 0, 7, black(), black(), false);
    pl.generate_box(6, 0, 10, 7, 0, 10, black(), black(), false);
    let mut x = 3;
    for i2 in 0..2 {
        for z in (2..=8).step_by(3) {
            pl.generate_box(x, 0, z, x, 2, z, light(), light(), false);
        }
        x = 10;
    }
    pl.generate_box(5, 0, 10, 5, 2, 10, light(), light(), false);
    pl.generate_box(8, 0, 10, 8, 2, 10, light(), light(), false);
    pl.generate_box(6, -1, 7, 7, -1, 8, black(), black(), false);
    water_box(pl, 6, -1, 3, 7, -1, 4);
    spawn_elder(pl, 6, 1, 6);
}
