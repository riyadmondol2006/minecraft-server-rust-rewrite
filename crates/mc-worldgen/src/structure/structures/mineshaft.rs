//! vanilla: `MineshaftStructure` + `MineshaftPieces`.

use mc_data::BlockState;
use mc_nbt::{Compound, List, Tag};

use crate::density::DfError;
use crate::density::parse::PResult;
use crate::structure::block::{self, default_state, with};
use crate::structure::geom::{BlockPos, BoundingBox, Direction};
use crate::structure::level::StructureLevel;
use crate::structure::nbt::put;
use crate::structure::piece::{Frame, PieceData, PieceType, Placer, StructurePiece, is_replaceable_by_structures, pieces_bounding_box};
use crate::structure::rand::{Rng, random_between_inclusive};
use crate::structure::{GenCtx, GenerationStub, Heightmap, StructureGenerator, StubPieces};

/// vanilla: `MineshaftStructure.Type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MineshaftType {
    Normal,
    Mesa,
}

impl MineshaftType {
    pub fn parse(s: &str) -> PResult<MineshaftType> {
        match s {
            "normal" => Ok(MineshaftType::Normal),
            "mesa" => Ok(MineshaftType::Mesa),
            o => Err(DfError(format!("unknown mineshaft type {o}"))),
        }
    }
    fn ordinal(self) -> i32 {
        match self {
            MineshaftType::Normal => 0,
            MineshaftType::Mesa => 1,
        }
    }
    pub fn wood(self) -> BlockState {
        default_state(if self == MineshaftType::Normal { "minecraft:oak_log" } else { "minecraft:dark_oak_log" })
    }
    pub fn planks(self) -> BlockState {
        default_state(if self == MineshaftType::Normal { "minecraft:oak_planks" } else { "minecraft:dark_oak_planks" })
    }
    pub fn fence(self) -> BlockState {
        default_state(if self == MineshaftType::Normal { "minecraft:oak_fence" } else { "minecraft:dark_oak_fence" })
    }
}

#[derive(Clone, Debug)]
pub enum Data {
    Room { mst: MineshaftType, entrances: Vec<BoundingBox> },
    Corridor { mst: MineshaftType, has_rails: bool, spider_corridor: bool, has_placed_spider: bool, num_sections: i32 },
    Crossing { mst: MineshaftType, direction: Direction, two_floored: bool },
    Stairs { mst: MineshaftType },
}

impl Data {
    fn mst(&self) -> MineshaftType {
        match self {
            Data::Room { mst, .. } | Data::Corridor { mst, .. } | Data::Crossing { mst, .. } | Data::Stairs { mst } => *mst,
        }
    }
}

fn data(p: &StructurePiece) -> &Data {
    match &p.data {
        PieceData::Mineshaft(d) => d,
        _ => unreachable!(),
    }
}

fn piece(ty: PieceType, gen_depth: i32, bb: BoundingBox, orientation: Option<Direction>, d: Data) -> StructurePiece {
    StructurePiece { ty, frame: Frame::new(bb, orientation), gen_depth, data: PieceData::Mineshaft(d) }
}

fn collides(pieces: &[StructurePiece], bb: &BoundingBox) -> bool {
    pieces.iter().any(|p| p.frame.bb.intersects(bb))
}

/// vanilla: `MineShaftCorridor.findCorridorSize`.
fn find_corridor_size(pieces: &[StructurePiece], r: &mut dyn Rng, x: i32, y: i32, z: i32, d: Direction) -> Option<BoundingBox> {
    let mut len = r.next_int_bound(3) + 2;
    while len > 0 {
        let bl = len * 5;
        let mut b = match d {
            Direction::South => BoundingBox::new(0, 0, 0, 2, 2, bl - 1),
            Direction::West => BoundingBox::new(-(bl - 1), 0, 0, 0, 2, 2),
            Direction::East => BoundingBox::new(0, 0, 0, bl - 1, 2, 2),
            _ => BoundingBox::new(0, 0, -(bl - 1), 2, 2, 0),
        };
        b.move_by(x, y, z);
        if !collides(pieces, &b) {
            return Some(b);
        }
        len -= 1;
    }
    None
}

/// vanilla: `MineShaftCrossing.findCrossing`.
fn find_crossing(pieces: &[StructurePiece], r: &mut dyn Rng, x: i32, y: i32, z: i32, d: Direction) -> Option<BoundingBox> {
    let y1 = if r.next_int_bound(4) == 0 { 6 } else { 2 };
    let mut b = match d {
        Direction::South => BoundingBox::new(-1, 0, 0, 3, y1, 4),
        Direction::West => BoundingBox::new(-4, 0, -1, 0, y1, 3),
        Direction::East => BoundingBox::new(0, 0, -1, 4, y1, 3),
        _ => BoundingBox::new(-1, 0, -4, 3, y1, 0),
    };
    b.move_by(x, y, z);
    if collides(pieces, &b) { None } else { Some(b) }
}

/// vanilla: `MineShaftStairs.findStairs`.
fn find_stairs(pieces: &[StructurePiece], x: i32, y: i32, z: i32, d: Direction) -> Option<BoundingBox> {
    let mut b = match d {
        Direction::South => BoundingBox::new(0, -5, 0, 2, 2, 8),
        Direction::West => BoundingBox::new(-8, -5, 0, 0, 2, 2),
        Direction::East => BoundingBox::new(0, -5, 0, 8, 2, 2),
        _ => BoundingBox::new(0, -5, -8, 2, 2, 0),
    };
    b.move_by(x, y, z);
    if collides(pieces, &b) { None } else { Some(b) }
}

/// vanilla: `MineshaftPieces.createRandomShaftPiece`.
#[allow(clippy::too_many_arguments)]
fn create_random_shaft_piece(
    pieces: &[StructurePiece],
    r: &mut dyn Rng,
    x: i32,
    y: i32,
    z: i32,
    d: Direction,
    gen_depth: i32,
    t: MineshaftType,
) -> Option<StructurePiece> {
    let sel = r.next_int_bound(100);
    if sel >= 80 {
        let bb = find_crossing(pieces, r, x, y, z, d)?;
        return Some(piece(
            PieceType::MineShaftCrossing,
            gen_depth,
            bb,
            None,
            Data::Crossing { mst: t, direction: d, two_floored: bb.y_span() > 3 },
        ));
    }
    if sel >= 70 {
        let bb = find_stairs(pieces, x, y, z, d)?;
        return Some(piece(PieceType::MineShaftStairs, gen_depth, bb, Some(d), Data::Stairs { mst: t }));
    }
    let bb = find_corridor_size(pieces, r, x, y, z, d)?;
    let has_rails = r.next_int_bound(3) == 0;
    let spider = !has_rails && r.next_int_bound(23) == 0;
    let num_sections = if d.axis() == crate::structure::geom::Axis::Z { bb.z_span() / 5 } else { bb.x_span() / 5 };
    Some(piece(
        PieceType::MineShaftCorridor,
        gen_depth,
        bb,
        Some(d),
        Data::Corridor { mst: t, has_rails, spider_corridor: spider, has_placed_spider: false, num_sections },
    ))
}

/// vanilla: `MineshaftPieces.generateAndAddPiece`; returns the new piece index.
#[allow(clippy::too_many_arguments)]
fn generate_and_add(pieces: &mut Vec<StructurePiece>, r: &mut dyn Rng, x: i32, y: i32, z: i32, d: Direction, depth: i32) -> Option<usize> {
    let start_bb = pieces[0].frame.bb;
    if depth > 8 || (x - start_bb.min_x).abs() > 80 || (z - start_bb.min_z).abs() > 80 {
        return None;
    }
    let t = data(&pieces[0]).mst();
    let p = create_random_shaft_piece(pieces, r, x, y, z, d, depth + 1, t)?;
    pieces.push(p);
    let idx = pieces.len() - 1;
    add_children(pieces, idx, r);
    Some(idx)
}

/// vanilla: `addChildren` of every mineshaft piece.
fn add_children(pieces: &mut Vec<StructurePiece>, idx: usize, r: &mut dyn Rng) {
    let bb = pieces[idx].frame.bb;
    let depth = pieces[idx].gen_depth;
    let orientation = pieces[idx].frame.orientation;
    match data(&pieces[idx]).clone() {
        Data::Room { .. } => {
            let mut height_space = bb.y_span() - 3 - 1;
            if height_space <= 0 {
                height_space = 1;
            }
            let add_entrance = |pieces: &mut Vec<StructurePiece>, e: BoundingBox| {
                if let PieceData::Mineshaft(Data::Room { entrances, .. }) = &mut pieces[idx].data {
                    entrances.push(e);
                }
            };
            let mut pos = 0;
            while pos < bb.x_span() {
                let pos2 = pos + r.next_int_bound(bb.x_span());
                if pos2 + 3 > bb.x_span() {
                    break;
                }
                let y = bb.min_y + r.next_int_bound(height_space) + 1;
                if let Some(c) = generate_and_add(pieces, r, bb.min_x + pos2, y, bb.min_z - 1, Direction::North, depth) {
                    let cb = pieces[c].frame.bb;
                    add_entrance(pieces, BoundingBox::new(cb.min_x, cb.min_y, bb.min_z, cb.max_x, cb.max_y, bb.min_z + 1));
                }
                pos = pos2 + 4;
            }
            let mut pos = 0;
            while pos < bb.x_span() {
                let pos2 = pos + r.next_int_bound(bb.x_span());
                if pos2 + 3 > bb.x_span() {
                    break;
                }
                let y = bb.min_y + r.next_int_bound(height_space) + 1;
                if let Some(c) = generate_and_add(pieces, r, bb.min_x + pos2, y, bb.max_z + 1, Direction::South, depth) {
                    let cb = pieces[c].frame.bb;
                    add_entrance(pieces, BoundingBox::new(cb.min_x, cb.min_y, bb.max_z - 1, cb.max_x, cb.max_y, bb.max_z));
                }
                pos = pos2 + 4;
            }
            let mut pos = 0;
            while pos < bb.z_span() {
                let pos2 = pos + r.next_int_bound(bb.z_span());
                if pos2 + 3 > bb.z_span() {
                    break;
                }
                let y = bb.min_y + r.next_int_bound(height_space) + 1;
                if let Some(c) = generate_and_add(pieces, r, bb.min_x - 1, y, bb.min_z + pos2, Direction::West, depth) {
                    let cb = pieces[c].frame.bb;
                    add_entrance(pieces, BoundingBox::new(bb.min_x, cb.min_y, cb.min_z, bb.min_x + 1, cb.max_y, cb.max_z));
                }
                pos = pos2 + 4;
            }
            let mut pos = 0;
            while pos < bb.z_span() {
                let pos2 = pos + r.next_int_bound(bb.z_span());
                if pos2 + 3 > bb.z_span() {
                    return;
                }
                let y = bb.min_y + r.next_int_bound(height_space) + 1;
                if let Some(c) = generate_and_add(pieces, r, bb.max_x + 1, y, bb.min_z + pos2, Direction::East, depth) {
                    let cb = pieces[c].frame.bb;
                    add_entrance(pieces, BoundingBox::new(bb.max_x - 1, cb.min_y, cb.min_z, bb.max_x, cb.max_y, cb.max_z));
                }
                pos = pos2 + 4;
            }
        }
        Data::Corridor { .. } => {
            let end = r.next_int_bound(4);
            if let Some(o) = orientation {
                match o {
                    Direction::South => {
                        if end <= 1 {
                            let y = bb.min_y - 1 + r.next_int_bound(3);
                            generate_and_add(pieces, r, bb.min_x, y, bb.max_z + 1, o, depth);
                        } else if end == 2 {
                            let y = bb.min_y - 1 + r.next_int_bound(3);
                            generate_and_add(pieces, r, bb.min_x - 1, y, bb.max_z - 3, Direction::West, depth);
                        } else {
                            let y = bb.min_y - 1 + r.next_int_bound(3);
                            generate_and_add(pieces, r, bb.max_x + 1, y, bb.max_z - 3, Direction::East, depth);
                        }
                    }
                    Direction::West => {
                        if end <= 1 {
                            let y = bb.min_y - 1 + r.next_int_bound(3);
                            generate_and_add(pieces, r, bb.min_x - 1, y, bb.min_z, o, depth);
                        } else if end == 2 {
                            let y = bb.min_y - 1 + r.next_int_bound(3);
                            generate_and_add(pieces, r, bb.min_x, y, bb.min_z - 1, Direction::North, depth);
                        } else {
                            let y = bb.min_y - 1 + r.next_int_bound(3);
                            generate_and_add(pieces, r, bb.min_x, y, bb.max_z + 1, Direction::South, depth);
                        }
                    }
                    Direction::East => {
                        if end <= 1 {
                            let y = bb.min_y - 1 + r.next_int_bound(3);
                            generate_and_add(pieces, r, bb.max_x + 1, y, bb.min_z, o, depth);
                        } else if end == 2 {
                            let y = bb.min_y - 1 + r.next_int_bound(3);
                            generate_and_add(pieces, r, bb.max_x - 3, y, bb.min_z - 1, Direction::North, depth);
                        } else {
                            let y = bb.min_y - 1 + r.next_int_bound(3);
                            generate_and_add(pieces, r, bb.max_x - 3, y, bb.max_z + 1, Direction::South, depth);
                        }
                    }
                    _ => {
                        if end <= 1 {
                            let y = bb.min_y - 1 + r.next_int_bound(3);
                            generate_and_add(pieces, r, bb.min_x, y, bb.min_z - 1, o, depth);
                        } else if end == 2 {
                            let y = bb.min_y - 1 + r.next_int_bound(3);
                            generate_and_add(pieces, r, bb.min_x - 1, y, bb.min_z, Direction::West, depth);
                        } else {
                            let y = bb.min_y - 1 + r.next_int_bound(3);
                            generate_and_add(pieces, r, bb.max_x + 1, y, bb.min_z, Direction::East, depth);
                        }
                    }
                }
            }
            if depth < 8 {
                if orientation == Some(Direction::North) || orientation == Some(Direction::South) {
                    let mut z = bb.min_z + 3;
                    while z + 3 <= bb.max_z {
                        let sel = r.next_int_bound(5);
                        if sel == 0 {
                            generate_and_add(pieces, r, bb.min_x - 1, bb.min_y, z, Direction::West, depth + 1);
                        } else if sel == 1 {
                            generate_and_add(pieces, r, bb.max_x + 1, bb.min_y, z, Direction::East, depth + 1);
                        }
                        z += 5;
                    }
                    return;
                }
                let mut x = bb.min_x + 3;
                while x + 3 <= bb.max_x {
                    let sel = r.next_int_bound(5);
                    if sel == 0 {
                        generate_and_add(pieces, r, x, bb.min_y, bb.min_z - 1, Direction::North, depth + 1);
                    } else if sel == 1 {
                        generate_and_add(pieces, r, x, bb.min_y, bb.max_z + 1, Direction::South, depth + 1);
                    }
                    x += 5;
                }
            }
        }
        Data::Crossing { direction, two_floored, .. } => {
            match direction {
                Direction::South => {
                    generate_and_add(pieces, r, bb.min_x + 1, bb.min_y, bb.max_z + 1, Direction::South, depth);
                    generate_and_add(pieces, r, bb.min_x - 1, bb.min_y, bb.min_z + 1, Direction::West, depth);
                    generate_and_add(pieces, r, bb.max_x + 1, bb.min_y, bb.min_z + 1, Direction::East, depth);
                }
                Direction::West => {
                    generate_and_add(pieces, r, bb.min_x + 1, bb.min_y, bb.min_z - 1, Direction::North, depth);
                    generate_and_add(pieces, r, bb.min_x + 1, bb.min_y, bb.max_z + 1, Direction::South, depth);
                    generate_and_add(pieces, r, bb.min_x - 1, bb.min_y, bb.min_z + 1, Direction::West, depth);
                }
                Direction::East => {
                    generate_and_add(pieces, r, bb.min_x + 1, bb.min_y, bb.min_z - 1, Direction::North, depth);
                    generate_and_add(pieces, r, bb.min_x + 1, bb.min_y, bb.max_z + 1, Direction::South, depth);
                    generate_and_add(pieces, r, bb.max_x + 1, bb.min_y, bb.min_z + 1, Direction::East, depth);
                }
                _ => {
                    generate_and_add(pieces, r, bb.min_x + 1, bb.min_y, bb.min_z - 1, Direction::North, depth);
                    generate_and_add(pieces, r, bb.min_x - 1, bb.min_y, bb.min_z + 1, Direction::West, depth);
                    generate_and_add(pieces, r, bb.max_x + 1, bb.min_y, bb.min_z + 1, Direction::East, depth);
                }
            }
            if two_floored {
                if r.next_bool() {
                    generate_and_add(pieces, r, bb.min_x + 1, bb.min_y + 3 + 1, bb.min_z - 1, Direction::North, depth);
                }
                if r.next_bool() {
                    generate_and_add(pieces, r, bb.min_x - 1, bb.min_y + 3 + 1, bb.min_z + 1, Direction::West, depth);
                }
                if r.next_bool() {
                    generate_and_add(pieces, r, bb.max_x + 1, bb.min_y + 3 + 1, bb.min_z + 1, Direction::East, depth);
                }
                if r.next_bool() {
                    generate_and_add(pieces, r, bb.min_x + 1, bb.min_y + 3 + 1, bb.max_z + 1, Direction::South, depth);
                }
            }
        }
        Data::Stairs { .. } => match orientation {
            Some(Direction::South) => {
                generate_and_add(pieces, r, bb.min_x, bb.min_y, bb.max_z + 1, Direction::South, depth);
            }
            Some(Direction::West) => {
                generate_and_add(pieces, r, bb.min_x - 1, bb.min_y, bb.min_z, Direction::West, depth);
            }
            Some(Direction::East) => {
                generate_and_add(pieces, r, bb.max_x + 1, bb.min_y, bb.min_z, Direction::East, depth);
            }
            Some(_) => {
                generate_and_add(pieces, r, bb.min_x, bb.min_y, bb.min_z - 1, Direction::North, depth);
            }
            None => {}
        },
    }
}

/// Move pieces (vanilla `StructurePiece.move` + `MineShaftRoom.move` for its entrances).
fn offset_all(pieces: &mut [StructurePiece], dy: i32) {
    for p in pieces.iter_mut() {
        p.frame.bb.move_by(0, dy, 0);
        if let PieceData::Mineshaft(Data::Room { entrances, .. }) = &mut p.data {
            for e in entrances {
                e.move_by(0, dy, 0);
            }
        }
    }
}

/// vanilla: `StructurePiecesBuilder.moveBelowSeaLevel`.
pub fn move_below_sea_level(
    pieces: &mut [StructurePiece],
    sea_level: i32,
    min_y: i32,
    r: &mut dyn Rng,
    offset: i32,
    mover: fn(&mut [StructurePiece], i32),
) -> i32 {
    let max_y = sea_level - offset;
    let bb = pieces_bounding_box(pieces).expect("pieces");
    let mut y1 = bb.y_span() + min_y + 1;
    if y1 < max_y {
        y1 += r.next_int_bound(max_y - y1);
    }
    let dy = y1 - bb.max_y;
    mover(pieces, dy);
    dy
}

/// vanilla: `MineshaftStructure.findGenerationPoint`.
pub fn find_generation_point<'s>(ctx: &mut GenCtx<'_>, t: MineshaftType) -> Option<GenerationStub<'s>> {
    ctx.random.next_double();
    let start = BlockPos::new(ctx.middle_block_x(), 50, ctx.min_block_z());
    let r = &mut ctx.random;
    let room_bb = {
        let west = (ctx.chunk.x << 4) + 2;
        let north = (ctx.chunk.z << 4) + 2;
        let a = r.next_int_bound(6);
        let b = r.next_int_bound(6);
        let c = r.next_int_bound(6);
        BoundingBox::new(west, 50, north, west + 7 + a, 54 + b, north + 7 + c)
    };
    let mut pieces = vec![piece(PieceType::MineShaftRoom, 0, room_bb, None, Data::Room { mst: t, entrances: Vec::new() })];
    add_children(&mut pieces, 0, &mut ctx.random);
    let sea = ctx.g.sea_level();
    let dy = if t == MineshaftType::Mesa {
        let center = pieces_bounding_box(&pieces).expect("pieces").center();
        let surface = ctx.g.base_height(center.x, center.z, Heightmap::WorldSurfaceWg);
        let target = if surface <= sea { sea } else { random_between_inclusive(&mut ctx.random, sea, surface) };
        let dy = target - center.y;
        offset_all(&mut pieces, dy);
        dy
    } else {
        let min_y = ctx.g.gen_min_y();
        move_below_sea_level(&mut pieces, sea, min_y, &mut ctx.random, 10, offset_all)
    };
    Some(GenerationStub { position: start.offset(0, dy, 0), pieces: StubPieces::Built(pieces) })
}

/// Piece NBT (`MineShaftPiece.addAdditionalSaveData` and subclasses).
pub fn save(_p: &StructurePiece, d: &Data, c: &mut Compound) {
    put(c, "MST", d.mst().ordinal());
    match d {
        Data::Room { entrances, .. } => {
            let l: Vec<Vec<i32>> = entrances.iter().map(|b| b.to_array().to_vec()).collect();
            c.insert("Entrances".into(), Tag::List(if l.is_empty() { List::Empty } else { List::IntArray(l) }));
        }
        Data::Corridor { has_rails, spider_corridor, has_placed_spider, num_sections, .. } => {
            put(c, "hr", *has_rails);
            put(c, "sc", *spider_corridor);
            put(c, "hps", *has_placed_spider);
            put(c, "Num", *num_sections);
        }
        Data::Crossing { direction, two_floored, .. } => {
            put(c, "tf", *two_floored);
            put(c, "D", direction.data_2d());
        }
        Data::Stairs { .. } => {}
    }
}

/// Piece from NBT (vanilla `MineShaft*` tag constructors).
pub fn load(c: &Compound) -> Option<Data> {
    let mst = if c.get("MST").and_then(|t| t.as_i32()) == Some(1) { MineshaftType::Mesa } else { MineshaftType::Normal };
    let id = c.get("id").and_then(|t| t.as_str())?;
    let b = |k: &str| c.get(k).and_then(|t| t.as_bool()).unwrap_or(false);
    Some(match id {
        "minecraft:msroom" => Data::Room {
            mst,
            entrances: c
                .get("Entrances")
                .and_then(|t| t.as_list())
                .map(|l| l.iter().filter_map(|t| t.as_int_array().and_then(BoundingBox::from_array)).collect())
                .unwrap_or_default(),
        },
        "minecraft:mscorridor" => Data::Corridor {
            mst,
            has_rails: b("hr"),
            spider_corridor: b("sc"),
            has_placed_spider: b("hps"),
            num_sections: c.get("Num").and_then(|t| t.as_i32()).unwrap_or(0),
        },
        "minecraft:mscrossing" => {
            Data::Crossing { mst, two_floored: b("tf"), direction: Direction::from_2d(c.get("D").and_then(|t| t.as_i32()).unwrap_or(0)) }
        }
        "minecraft:msstairs" => Data::Stairs { mst },
        _ => return None,
    })
}

// ------------------------------------------------------------------------------------- placement

fn cave_air() -> BlockState {
    default_state("minecraft:cave_air")
}

/// vanilla: `MineShaftPiece.isInInvalidLocation`.
fn is_in_invalid_location(f: &Frame, g: &StructureGenerator, level: &mut dyn StructureLevel, chunk_bb: BoundingBox) -> bool {
    let bb = f.bb;
    let x0 = (bb.min_x - 1).max(chunk_bb.min_x);
    let y0 = (bb.min_y - 1).max(chunk_bb.min_y);
    let z0 = (bb.min_z - 1).max(chunk_bb.min_z);
    let x1 = (bb.max_x + 1).min(chunk_bb.max_x);
    let y1 = (bb.max_y + 1).min(chunk_bb.max_y);
    let z1 = (bb.max_z + 1).min(chunk_bb.max_z);
    let center = BlockPos::new((x0 + x1) / 2, (y0 + y1) / 2, (z0 + z1) / 2);
    if g.reg.biome_tag_contains("minecraft:mineshaft_blocking", &level.biome(center)) {
        return true;
    }
    let liq = |l: &dyn StructureLevel, x, y, z| block::liquid(l.block_state(BlockPos::new(x, y, z)));
    for x in x0..=x1 {
        for z in z0..=z1 {
            if liq(level, x, y0, z) || liq(level, x, y1, z) {
                return true;
            }
        }
    }
    for x in x0..=x1 {
        for y in y0..=y1 {
            if liq(level, x, y, z0) || liq(level, x, y, z1) {
                return true;
            }
        }
    }
    for z in z0..=z1 {
        for y in y0..=y1 {
            if liq(level, x0, y, z) || liq(level, x1, y, z) {
                return true;
            }
        }
    }
    false
}

/// vanilla: `MineShaftPiece.setPlanksBlock`.
fn set_planks(pl: &mut Placer<'_, '_>, planks: BlockState, x: i32, y: i32, z: i32) {
    if !pl.is_interior(x, y, z) {
        return;
    }
    let pos = pl.world_pos(x, y, z);
    let existing = pl.level.block_state(pos);
    if !block::face_sturdy_at(existing, Direction::Up, pos) {
        pl.level.set_block(pos, planks, 2);
    }
}

/// vanilla: `MineShaftPiece.postProcess` dispatch.
pub fn post_process(
    p: &mut StructurePiece,
    g: &StructureGenerator,
    level: &mut dyn StructureLevel,
    random: &mut dyn Rng,
    chunk_bb: BoundingBox,
) {
    let f = p.frame;
    if is_in_invalid_location(&f, g, level, chunk_bb) {
        return;
    }
    let PieceData::Mineshaft(d) = &mut p.data else { return };
    let t = d.mst();
    let guard = move |s: BlockState| {
        !(s.block() == t.planks().block()
            || s.block() == t.wood().block()
            || s.block() == t.fence().block()
            || block::is(s, "minecraft:iron_chain"))
    };
    let mut pl = Placer::new(f, level, chunk_bb);
    pl.guard = Some(&guard);
    let ca = cave_air();
    let bb = f.bb;
    match d {
        Data::Room { entrances, .. } => {
            pl.generate_box(bb.min_x, bb.min_y + 1, bb.min_z, bb.max_x, (bb.min_y + 3).min(bb.max_y), bb.max_z, ca, ca, false);
            for e in entrances.iter() {
                pl.generate_box(e.min_x, e.max_y - 2, e.min_z, e.max_x, e.max_y, e.max_z, ca, ca, false);
            }
            pl.generate_upper_half_sphere(bb.min_x, bb.min_y + 4, bb.min_z, bb.max_x, bb.max_y, bb.max_z, ca, false);
        }
        Data::Corridor { has_rails, spider_corridor, has_placed_spider, num_sections, .. } => {
            let length = *num_sections * 5 - 1;
            let planks = t.planks();
            pl.generate_box(0, 0, 0, 2, 1, length, ca, ca, false);
            pl.generate_maybe_box(random, 0.8, 0, 2, 0, 2, 2, length, ca, ca, false, false);
            if *spider_corridor {
                pl.generate_maybe_box(random, 0.6, 0, 0, 0, 2, 1, length, default_state("minecraft:cobweb"), ca, false, true);
            }
            for section in 0..*num_sections {
                let z = 2 + section * 5;
                place_support(&mut pl, t, 0, 0, z, 2, 2, random);
                maybe_place_cobweb(&mut pl, random, 0.1, 0, 2, z - 1);
                maybe_place_cobweb(&mut pl, random, 0.1, 2, 2, z - 1);
                maybe_place_cobweb(&mut pl, random, 0.1, 0, 2, z + 1);
                maybe_place_cobweb(&mut pl, random, 0.1, 2, 2, z + 1);
                maybe_place_cobweb(&mut pl, random, 0.05, 0, 2, z - 2);
                maybe_place_cobweb(&mut pl, random, 0.05, 2, 2, z - 2);
                maybe_place_cobweb(&mut pl, random, 0.05, 0, 2, z + 2);
                maybe_place_cobweb(&mut pl, random, 0.05, 2, 2, z + 2);
                if random.next_int_bound(100) == 0 {
                    create_minecart_chest(&mut pl, random, 2, 0, z - 1, "minecraft:chests/abandoned_mineshaft");
                }
                if random.next_int_bound(100) == 0 {
                    create_minecart_chest(&mut pl, random, 0, 0, z + 1, "minecraft:chests/abandoned_mineshaft");
                }
                if *spider_corridor && !*has_placed_spider {
                    let new_z = z - 1 + random.next_int_bound(3);
                    let pos = pl.world_pos(1, 0, new_z);
                    if pl.chunk_bb.is_inside_pos(pos) && pl.is_interior(1, 0, new_z) {
                        *has_placed_spider = true;
                        pl.level.set_block(pos, default_state("minecraft:spawner"), 2);
                        set_spawner_entity(pl.level, pos, "minecraft:cave_spider");
                    }
                }
            }
            for x in 0..=2 {
                for z in 0..=length {
                    set_planks(&mut pl, planks, x, -1, z);
                }
            }
            place_double_lower_or_upper_support(&mut pl, g, t, 0, -1, 2);
            if *num_sections > 1 {
                place_double_lower_or_upper_support(&mut pl, g, t, 0, -1, length - 2);
            }
            if *has_rails {
                let rail = block::state("minecraft:rail[shape=north_south]");
                for z in 0..=length {
                    let floor = pl.get_block(1, -1, z);
                    if !floor.is_air() && block::solid_render(floor) {
                        let prob = if pl.is_interior(1, 0, z) { 0.7 } else { 0.9 };
                        pl.maybe_generate_block(random, prob, 1, 0, z, rail);
                    }
                }
            }
        }
        Data::Crossing { two_floored, .. } => {
            let planks = t.planks();
            if *two_floored {
                pl.generate_box(bb.min_x + 1, bb.min_y, bb.min_z, bb.max_x - 1, bb.min_y + 3 - 1, bb.max_z, ca, ca, false);
                pl.generate_box(bb.min_x, bb.min_y, bb.min_z + 1, bb.max_x, bb.min_y + 3 - 1, bb.max_z - 1, ca, ca, false);
                pl.generate_box(bb.min_x + 1, bb.max_y - 2, bb.min_z, bb.max_x - 1, bb.max_y, bb.max_z, ca, ca, false);
                pl.generate_box(bb.min_x, bb.max_y - 2, bb.min_z + 1, bb.max_x, bb.max_y, bb.max_z - 1, ca, ca, false);
                pl.generate_box(bb.min_x + 1, bb.min_y + 3, bb.min_z + 1, bb.max_x - 1, bb.min_y + 3, bb.max_z - 1, ca, ca, false);
            } else {
                pl.generate_box(bb.min_x + 1, bb.min_y, bb.min_z, bb.max_x - 1, bb.max_y, bb.max_z, ca, ca, false);
                pl.generate_box(bb.min_x, bb.min_y, bb.min_z + 1, bb.max_x, bb.max_y, bb.max_z - 1, ca, ca, false);
            }
            for (x, z) in
                [(bb.min_x + 1, bb.min_z + 1), (bb.min_x + 1, bb.max_z - 1), (bb.max_x - 1, bb.min_z + 1), (bb.max_x - 1, bb.max_z - 1)]
            {
                if !pl.get_block(x, bb.max_y + 1, z).is_air() {
                    pl.generate_box(x, bb.min_y, z, x, bb.max_y, z, planks, ca, false);
                }
            }
            let y = bb.min_y - 1;
            for x in bb.min_x..=bb.max_x {
                for z in bb.min_z..=bb.max_z {
                    set_planks(&mut pl, planks, x, y, z);
                }
            }
        }
        Data::Stairs { .. } => {
            pl.generate_box(0, 5, 0, 2, 7, 1, ca, ca, false);
            pl.generate_box(0, 0, 7, 2, 2, 8, ca, ca, false);
            for i in 0..5 {
                pl.generate_box(0, 5 - i - if i < 4 { 1 } else { 0 }, 2 + i, 2, 7 - i, 2 + i, ca, ca, false);
            }
        }
    }
}

/// vanilla: `SpawnerBlockEntity.setEntityId` (spawn data entity id).
pub fn set_spawner_entity(level: &mut dyn StructureLevel, pos: BlockPos, entity: &str) {
    if let Some(be) = level.block_entity(pos) {
        let mut entity_tag = Compound::new();
        put(&mut entity_tag, "id", entity);
        let mut spawn = Compound::new();
        spawn.insert("entity".into(), Tag::Compound(entity_tag));
        be.insert("SpawnData".into(), Tag::Compound(spawn));
    }
}

/// vanilla: `MineShaftCorridor.createChest` (a chest minecart on a rail).
fn create_minecart_chest(pl: &mut Placer<'_, '_>, random: &mut dyn Rng, x: i32, y: i32, z: i32, loot: &str) -> bool {
    let pos = pl.world_pos(x, y, z);
    if pl.chunk_bb.is_inside_pos(pos) && pl.level.block_state(pos).is_air() && !pl.level.block_state(pos.below()).is_air() {
        let shape = if random.next_bool() { "north_south" } else { "east_west" };
        let rail = with(default_state("minecraft:rail"), "shape", shape);
        pl.place_block(rail, x, y, z);
        let mut e = Compound::new();
        put(&mut e, "id", "minecraft:chest_minecart");
        let p = vec![pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];
        e.insert("Pos".into(), Tag::List(List::Double(p)));
        put(&mut e, "LootTable", loot);
        let seed = random.next_long();
        if seed != 0 {
            put(&mut e, "LootTableSeed", seed);
        }
        pl.level.add_entity(e);
        return true;
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn place_support(pl: &mut Placer<'_, '_>, t: MineshaftType, x0: i32, y0: i32, z: i32, y1: i32, x1: i32, random: &mut dyn Rng) {
    // vanilla: `MineShaftCorridor.isSupportingBox`
    for x in x0..=x1 {
        if pl.get_block(x, y1 + 1, z).is_air() {
            return;
        }
    }
    let planks = t.planks();
    let fence = t.fence();
    let ca = cave_air();
    pl.generate_box(x0, y0, z, x0, y1 - 1, z, with(fence, "west", "true"), ca, false);
    pl.generate_box(x1, y0, z, x1, y1 - 1, z, with(fence, "east", "true"), ca, false);
    if random.next_int_bound(4) == 0 {
        pl.generate_box(x0, y1, z, x0, y1, z, planks, ca, false);
        pl.generate_box(x1, y1, z, x1, y1, z, planks, ca, false);
    } else {
        pl.generate_box(x0, y1, z, x1, y1, z, planks, ca, false);
        pl.maybe_generate_block(random, 0.05, x0 + 1, y1, z - 1, block::state("minecraft:wall_torch[facing=south]"));
        pl.maybe_generate_block(random, 0.05, x0 + 1, y1, z + 1, block::state("minecraft:wall_torch[facing=north]"));
    }
}

fn maybe_place_cobweb(pl: &mut Placer<'_, '_>, random: &mut dyn Rng, prob: f32, x: i32, y: i32, z: i32) {
    if pl.is_interior(x, y, z) && random.next_float() < prob && has_sturdy_neighbours(pl, x, y, z, 2) {
        pl.place_block(default_state("minecraft:cobweb"), x, y, z);
    }
}

fn has_sturdy_neighbours(pl: &Placer<'_, '_>, x: i32, y: i32, z: i32, count: i32) -> bool {
    let base = pl.world_pos(x, y, z);
    let mut n = 0;
    for d in Direction::ALL {
        let p = base.relative(d);
        if pl.chunk_bb.is_inside_pos(p) && block::face_sturdy_at(pl.level.block_state(p), d.opposite(), p) {
            n += 1;
            if n >= count {
                return true;
            }
        }
    }
    false
}

fn place_double_lower_or_upper_support(pl: &mut Placer<'_, '_>, g: &StructureGenerator, t: MineshaftType, x: i32, y: i32, z: i32) {
    let wood = t.wood();
    let planks = t.planks();
    if pl.get_block(x, y, z).block() == planks.block() {
        fill_pillar_down_or_chain_up(pl, g, t, wood, x, y, z);
    }
    if pl.get_block(x + 2, y, z).block() == planks.block() {
        fill_pillar_down_or_chain_up(pl, g, t, wood, x + 2, y, z);
    }
}

/// vanilla: `MineShaftCorridor.fillPillarDownOrChainUp`.
fn fill_pillar_down_or_chain_up(
    pl: &mut Placer<'_, '_>,
    g: &StructureGenerator,
    t: MineshaftType,
    pillar: BlockState,
    x: i32,
    y: i32,
    z: i32,
) {
    let start = pl.world_pos(x, y, z);
    if !pl.chunk_bb.is_inside_pos(start) {
        return;
    }
    let world_y = start.y;
    let mut dist = 1;
    let mut check_below = true;
    let mut check_above = true;
    let unstable = |s: BlockState| block::is(s, "minecraft:lava");
    while check_below || check_above {
        if check_below {
            let p = BlockPos::new(start.x, world_y - dist, start.z);
            let below = pl.level.block_state(p);
            let empty_below = is_replaceable_by_structures(below) && !unstable(below);
            if !empty_below && block::face_sturdy_at(below, Direction::Up, p) {
                for py in (world_y - dist + 1)..world_y {
                    pl.level.set_block(BlockPos::new(start.x, py, start.z), pillar, 2);
                }
                return;
            }
            check_below = dist <= 20 && empty_below && p.y > pl.level.min_y() + 1;
        }
        if check_above {
            let p = BlockPos::new(start.x, world_y + dist, start.z);
            let above = pl.level.block_state(p);
            let empty_above = is_replaceable_by_structures(above);
            if !empty_above && can_hang_chain_below(g, p, above) {
                pl.level.set_block(BlockPos::new(start.x, world_y + 1, start.z), t.fence(), 2);
                let chain = default_state("minecraft:iron_chain");
                for py in (world_y + 2)..(world_y + dist) {
                    pl.level.set_block(BlockPos::new(start.x, py, start.z), chain, 2);
                }
                return;
            }
            check_above = dist <= 50 && empty_above && p.y < pl.level.max_y();
        }
        dist += 1;
    }
}

/// vanilla: `Block.canSupportCenter(level, pos, DOWN) && !(block instanceof FallingBlock)`.
fn can_hang_chain_below(g: &StructureGenerator, p: BlockPos, above: BlockState) -> bool {
    let unstable = g.reg.block_tag("minecraft:unstable_bottom_center").map(|t| t.contains(above.block())).unwrap_or(false);
    !unstable && block::center_support_down_at(above, p) && !block::is_falling_block(above)
}
