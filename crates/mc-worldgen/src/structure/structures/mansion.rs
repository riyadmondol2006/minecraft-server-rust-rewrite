//! vanilla: `WoodlandMansionStructure` + `WoodlandMansionPieces` (layout grid, piece placer, data
//! markers, `afterPlace` foundation).

use std::sync::Arc;

use crate::structure::block::{default_state, with_dir};
use crate::structure::geom::{BlockPos, BoundingBox, Direction, Mirror, Rotation};
use crate::structure::level::StructureLevel;
use crate::structure::nbt::put;
use crate::structure::piece::{PieceType, StructurePiece, create_chest_at};
use crate::structure::processor::Processor;
use crate::structure::rand::{Rng, shuffle};
use crate::structure::template::{PlaceSettings, TemplateExtra, TemplateManager, new_template_piece, zero_position_with_transform};
use crate::structure::{GenCtx, GenerationStub, StubPieces};

const CORRIDOR: i32 = 1;
const ROOM: i32 = 2;
const START_ROOM: i32 = 3;
const BLOCKED: i32 = 5;
const ROOM_1X1: i32 = 65536;
const ROOM_1X2: i32 = 131072;
const ROOM_2X2: i32 = 262144;
const ROOM_ORIGIN_FLAG: i32 = 1048576;
const ROOM_DOOR_FLAG: i32 = 2097152;
const ROOM_STAIRS_FLAG: i32 = 4194304;
const ROOM_CORRIDOR_FLAG: i32 = 8388608;
const ROOM_TYPE_MASK: i32 = 983040;
const ROOM_ID_MASK: i32 = 65535;

/// vanilla: `WoodlandMansionPieces.SimpleGrid`.
#[derive(Clone)]
struct Grid {
    w: i32,
    h: i32,
    outside: i32,
    cells: Vec<i32>,
}

impl Grid {
    fn new(w: i32, h: i32, outside: i32) -> Grid {
        Grid { w, h, outside, cells: vec![0; (w * h) as usize] }
    }
    fn set(&mut self, x: i32, y: i32, v: i32) {
        if x >= 0 && x < self.w && y >= 0 && y < self.h {
            self.cells[(x * self.h + y) as usize] = v;
        }
    }
    fn set_box(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, v: i32) {
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.set(x, y, v);
            }
        }
    }
    fn get(&self, x: i32, y: i32) -> i32 {
        if x >= 0 && x < self.w && y >= 0 && y < self.h { self.cells[(x * self.h + y) as usize] } else { self.outside }
    }
    fn set_if(&mut self, x: i32, y: i32, if_value: i32, v: i32) {
        if self.get(x, y) == if_value {
            self.set(x, y, v);
        }
    }
    fn edges_to(&self, x: i32, y: i32, v: i32) -> bool {
        self.get(x - 1, y) == v || self.get(x + 1, y) == v || self.get(x, y + 1) == v || self.get(x, y - 1) == v
    }
}

fn is_house(g: &Grid, x: i32, y: i32) -> bool {
    matches!(g.get(x, y), 1..=4)
}

/// vanilla: `MansionGrid`.
struct MansionGrid {
    base: Grid,
    third: Grid,
    floor_rooms: [Grid; 3],
    entrance_x: i32,
    entrance_y: i32,
}

/// vanilla: `MansionGrid.recursiveCorridor`.
fn recursive_corridor(g: &mut Grid, random: &mut dyn Rng, x: i32, y: i32, heading: Direction, depth: i32) {
    if depth <= 0 {
        return;
    }
    let (hx, hz) = (heading.step_x(), heading.step_z());
    g.set(x, y, CORRIDOR);
    g.set_if(x + hx, y + hz, 0, CORRIDOR);
    for _ in 0..8 {
        let next = Direction::from_2d(random.next_int_bound(4));
        if next != heading.opposite() && (next != Direction::East || !random.next_bool()) {
            let (nx, ny) = (x + hx, y + hz);
            let (dx, dz) = (next.step_x(), next.step_z());
            if g.get(nx + dx, ny + dz) == 0 && g.get(nx + dx * 2, ny + dz * 2) == 0 {
                recursive_corridor(g, random, x + hx + dx, y + hz + dz, next, depth - 1);
                break;
            }
        }
    }
    let (cw, ccw) = (heading.clockwise(), heading.counter_clockwise());
    g.set_if(x + cw.step_x(), y + cw.step_z(), 0, ROOM);
    g.set_if(x + ccw.step_x(), y + ccw.step_z(), 0, ROOM);
    g.set_if(x + hx + cw.step_x(), y + hz + cw.step_z(), 0, ROOM);
    g.set_if(x + hx + ccw.step_x(), y + hz + ccw.step_z(), 0, ROOM);
    g.set_if(x + hx * 2, y + hz * 2, 0, ROOM);
    g.set_if(x + cw.step_x() * 2, y + cw.step_z() * 2, 0, ROOM);
    g.set_if(x + ccw.step_x() * 2, y + ccw.step_z() * 2, 0, ROOM);
}

/// vanilla: `MansionGrid.cleanEdges`.
fn clean_edges(g: &mut Grid) -> bool {
    let mut touched = false;
    for y in 0..g.h {
        for x in 0..g.w {
            if g.get(x, y) != 0 {
                continue;
            }
            let h = |x: i32, y: i32| is_house(g, x, y) as i32;
            let direct = h(x + 1, y) + h(x - 1, y) + h(x, y + 1) + h(x, y - 1);
            if direct >= 3 {
                g.set(x, y, ROOM);
                touched = true;
            } else if direct == 2 {
                let diagonal = h(x + 1, y + 1) + h(x - 1, y + 1) + h(x + 1, y - 1) + h(x - 1, y - 1);
                if diagonal <= 1 {
                    g.set(x, y, ROOM);
                    touched = true;
                }
            }
        }
    }
    touched
}

/// vanilla: `MansionGrid.identifyRooms`.
fn identify_rooms(from: &Grid, rooms: &mut Grid, random: &mut dyn Rng) {
    let mut pos = Vec::new();
    for y in 0..from.h {
        for x in 0..from.w {
            if from.get(x, y) == ROOM {
                pos.push((x, y));
            }
        }
    }
    shuffle(&mut pos, random);
    let mut room_id = 10;
    for (x, y) in pos {
        if rooms.get(x, y) != 0 {
            continue;
        }
        let (mut x0, mut x1, mut y0, mut y1) = (x, x, y, y);
        let mut ty = ROOM_1X1;
        let free = |rx: i32, ry: i32| rooms.get(rx, ry) == 0 && from.get(rx, ry) == ROOM;
        if rooms.get(x + 1, y) == 0
            && rooms.get(x, y + 1) == 0
            && rooms.get(x + 1, y + 1) == 0
            && from.get(x + 1, y) == ROOM
            && from.get(x, y + 1) == ROOM
            && from.get(x + 1, y + 1) == ROOM
        {
            x1 += 1;
            y1 += 1;
            ty = ROOM_2X2;
        } else if rooms.get(x - 1, y) == 0
            && rooms.get(x, y + 1) == 0
            && rooms.get(x - 1, y + 1) == 0
            && from.get(x - 1, y) == ROOM
            && from.get(x, y + 1) == ROOM
            && from.get(x - 1, y + 1) == ROOM
        {
            x0 -= 1;
            y1 += 1;
            ty = ROOM_2X2;
        } else if rooms.get(x - 1, y) == 0
            && rooms.get(x, y - 1) == 0
            && rooms.get(x - 1, y - 1) == 0
            && from.get(x - 1, y) == ROOM
            && from.get(x, y - 1) == ROOM
            && from.get(x - 1, y - 1) == ROOM
        {
            x0 -= 1;
            y0 -= 1;
            ty = ROOM_2X2;
        } else if free(x + 1, y) {
            x1 += 1;
            ty = ROOM_1X2;
        } else if free(x, y + 1) {
            y1 += 1;
            ty = ROOM_1X2;
        } else if free(x - 1, y) {
            x0 -= 1;
            ty = ROOM_1X2;
        } else if free(x, y - 1) {
            y0 -= 1;
            ty = ROOM_1X2;
        }
        let mut door_x = if random.next_bool() { x0 } else { x1 };
        let mut door_y = if random.next_bool() { y0 } else { y1 };
        let mut door_flag = ROOM_DOOR_FLAG;
        let flip = |v: i32, a: i32, b: i32| if v == a { b } else { a };
        if !from.edges_to(door_x, door_y, CORRIDOR) {
            door_x = flip(door_x, x0, x1);
            door_y = flip(door_y, y0, y1);
            if !from.edges_to(door_x, door_y, CORRIDOR) {
                door_y = flip(door_y, y0, y1);
                if !from.edges_to(door_x, door_y, CORRIDOR) {
                    door_x = flip(door_x, x0, x1);
                    door_y = flip(door_y, y0, y1);
                    if !from.edges_to(door_x, door_y, CORRIDOR) {
                        door_flag = 0;
                        door_x = x0;
                        door_y = y0;
                    }
                }
            }
        }
        for ry in y0..=y1 {
            for rx in x0..=x1 {
                if rx == door_x && ry == door_y {
                    rooms.set(rx, ry, ROOM_ORIGIN_FLAG | door_flag | ty | room_id);
                } else {
                    rooms.set(rx, ry, ty | room_id);
                }
            }
        }
        room_id += 1;
    }
}

impl MansionGrid {
    fn new(random: &mut dyn Rng) -> MansionGrid {
        let (ex, ey) = (7, 4);
        let mut base = Grid::new(11, 11, BLOCKED);
        base.set_box(ex, ey, ex + 1, ey + 1, START_ROOM);
        base.set_box(ex - 1, ey, ex - 1, ey + 1, ROOM);
        base.set_box(ex + 2, ey - 2, ex + 3, ey + 3, BLOCKED);
        base.set_box(ex + 1, ey - 2, ex + 1, ey - 1, CORRIDOR);
        base.set_box(ex + 1, ey + 2, ex + 1, ey + 3, CORRIDOR);
        base.set(ex - 1, ey - 1, CORRIDOR);
        base.set(ex - 1, ey + 2, CORRIDOR);
        base.set_box(0, 0, 11, 1, BLOCKED);
        base.set_box(0, 9, 11, 11, BLOCKED);
        recursive_corridor(&mut base, random, ex, ey - 2, Direction::West, 6);
        recursive_corridor(&mut base, random, ex, ey + 3, Direction::West, 6);
        recursive_corridor(&mut base, random, ex - 2, ey - 1, Direction::West, 3);
        recursive_corridor(&mut base, random, ex - 2, ey + 2, Direction::West, 3);
        while clean_edges(&mut base) {}
        let mut floor_rooms = [Grid::new(11, 11, BLOCKED), Grid::new(11, 11, BLOCKED), Grid::new(11, 11, BLOCKED)];
        identify_rooms(&base, &mut floor_rooms[0], random);
        identify_rooms(&base, &mut floor_rooms[1], random);
        floor_rooms[0].set_box(ex + 1, ey, ex + 1, ey + 1, ROOM_CORRIDOR_FLAG);
        floor_rooms[1].set_box(ex + 1, ey, ex + 1, ey + 1, ROOM_CORRIDOR_FLAG);
        let third = Grid::new(base.w, base.h, BLOCKED);
        let mut m = MansionGrid { base, third, floor_rooms, entrance_x: ex, entrance_y: ey };
        m.setup_third_floor(random);
        let (third, rooms2) = (&m.third, &mut m.floor_rooms[2]);
        identify_rooms(third, rooms2, random);
        m
    }

    fn is_room_id(&self, x: i32, y: i32, floor: usize, room_id: i32) -> bool {
        (self.floor_rooms[floor].get(x, y) & ROOM_ID_MASK) == room_id
    }

    /// vanilla: `MansionGrid.get1x2RoomDirection`.
    fn room_1x2_direction(&self, x: i32, y: i32, floor: usize, room_id: i32) -> Option<Direction> {
        Direction::HORIZONTAL.into_iter().find(|d| self.is_room_id(x + d.step_x(), y + d.step_z(), floor, room_id))
    }

    /// vanilla: `MansionGrid.setupThirdFloor`.
    fn setup_third_floor(&mut self, random: &mut dyn Rng) {
        let mut potential = Vec::new();
        for y in 0..self.third.h {
            for x in 0..self.third.w {
                let d = self.floor_rooms[1].get(x, y);
                if d & ROOM_TYPE_MASK == ROOM_1X2 && d & ROOM_DOOR_FLAG == ROOM_DOOR_FLAG {
                    potential.push((x, y));
                }
            }
        }
        let (w, h) = (self.third.w, self.third.h);
        if potential.is_empty() {
            self.third.set_box(0, 0, w, h, BLOCKED);
            return;
        }
        let (rx, ry) = potential[random.next_int_bound(potential.len() as i32) as usize];
        let data = self.floor_rooms[1].get(rx, ry);
        self.floor_rooms[1].set(rx, ry, data | ROOM_STAIRS_FLAG);
        let Some(dir) = self.room_1x2_direction(rx, ry, 1, data & ROOM_ID_MASK) else {
            // vanilla would throw on a 1x2 room without its second cell; unreachable by construction
            self.third.set_box(0, 0, w, h, BLOCKED);
            return;
        };
        let (ex, ey) = (rx + dir.step_x(), ry + dir.step_z());
        for y in 0..h {
            for x in 0..w {
                if !is_house(&self.base, x, y) {
                    self.third.set(x, y, BLOCKED);
                } else if x == rx && y == ry {
                    self.third.set(x, y, START_ROOM);
                } else if x == ex && y == ey {
                    self.third.set(x, y, START_ROOM);
                    self.floor_rooms[2].set(x, y, ROOM_CORRIDOR_FLAG);
                }
            }
        }
        let corridors: Vec<Direction> =
            Direction::HORIZONTAL.into_iter().filter(|d| self.third.get(ex + d.step_x(), ey + d.step_z()) == 0).collect();
        if corridors.is_empty() {
            self.third.set_box(0, 0, w, h, BLOCKED);
            self.floor_rooms[1].set(rx, ry, data);
        } else {
            let d = corridors[random.next_int_bound(corridors.len() as i32) as usize];
            recursive_corridor(&mut self.third, random, ex + d.step_x(), ey + d.step_z(), d, 4);
            while clean_edges(&mut self.third) {}
        }
    }
}

/// vanilla: `WoodlandMansionPieces.PlacementData`.
struct PlacementData {
    rotation: Rotation,
    position: BlockPos,
    wall_type: &'static str,
}

/// vanilla: `FloorRoomCollection` (floor 0 = first, 1 and 2 = second/third).
fn get_1x1(floor: usize, r: &mut dyn Rng) -> String {
    if floor == 0 { format!("1x1_a{}", r.next_int_bound(5) + 1) } else { format!("1x1_b{}", r.next_int_bound(5) + 1) }
}
fn get_1x1_secret(r: &mut dyn Rng) -> String {
    format!("1x1_as{}", r.next_int_bound(4) + 1)
}
fn get_1x2_side(floor: usize, r: &mut dyn Rng, stairs: bool) -> String {
    if floor == 0 {
        format!("1x2_a{}", r.next_int_bound(9) + 1)
    } else if stairs {
        "1x2_c_stairs".into()
    } else {
        format!("1x2_c{}", r.next_int_bound(4) + 1)
    }
}
fn get_1x2_front(floor: usize, r: &mut dyn Rng, stairs: bool) -> String {
    if floor == 0 {
        format!("1x2_b{}", r.next_int_bound(5) + 1)
    } else if stairs {
        "1x2_d_stairs".into()
    } else {
        format!("1x2_d{}", r.next_int_bound(5) + 1)
    }
}
fn get_1x2_secret(floor: usize, r: &mut dyn Rng) -> String {
    if floor == 0 { format!("1x2_s{}", r.next_int_bound(2) + 1) } else { format!("1x2_se{}", r.next_int_bound(1) + 1) }
}
fn get_2x2(floor: usize, r: &mut dyn Rng) -> String {
    if floor == 0 { format!("2x2_a{}", r.next_int_bound(4) + 1) } else { format!("2x2_b{}", r.next_int_bound(5) + 1) }
}

/// vanilla: `WoodlandMansionPiece.makeSettings`.
pub fn make_settings(mirror: Mirror, rotation: Rotation) -> PlaceSettings {
    PlaceSettings {
        rotation,
        mirror,
        ignore_entities: true,
        processors: vec![Arc::new(Processor::BlockIgnore(vec![crate::structure::block::block("minecraft:structure_block")]))],
        ..PlaceSettings::default()
    }
}

/// vanilla: `MansionPiecePlacer`.
struct PiecePlacer<'a, 'r> {
    tm: &'a TemplateManager,
    random: &'r mut dyn Rng,
    start_x: i32,
    start_y: i32,
    pieces: Vec<StructurePiece>,
}

fn rot_pos(p: BlockPos, r: Rotation) -> BlockPos {
    match r {
        Rotation::None => p,
        Rotation::Clockwise90 => BlockPos::new(-p.z, p.y, p.x),
        Rotation::Clockwise180 => BlockPos::new(-p.x, p.y, -p.z),
        Rotation::CounterClockwise90 => BlockPos::new(p.z, p.y, -p.x),
    }
}

impl PiecePlacer<'_, '_> {
    fn add(&mut self, name: &str, pos: BlockPos, rotation: Rotation) {
        self.add_m(name, pos, rotation, Mirror::None);
    }
    fn add_m(&mut self, name: &str, pos: BlockPos, rotation: Rotation, mirror: Mirror) {
        let loc = format!("minecraft:woodland_mansion/{name}");
        self.pieces.push(new_template_piece(
            PieceType::WoodlandMansionPiece,
            0,
            self.tm,
            &loc,
            name,
            make_settings(mirror, rotation),
            pos,
            TemplateExtra::Mansion,
        ));
    }
    fn traverse_wall_piece(&mut self, d: &mut PlacementData) {
        let p = d.position.relative_n(d.rotation.rotate(Direction::East), 7);
        self.add(d.wall_type, p, d.rotation);
        d.position = d.position.relative_n(d.rotation.rotate(Direction::South), 8);
    }
    fn traverse_turn(&mut self, d: &mut PlacementData) {
        d.position = d.position.relative_n(d.rotation.rotate(Direction::South), -1);
        self.add("wall_corner", d.position, d.rotation);
        d.position = d.position.relative_n(d.rotation.rotate(Direction::South), -7);
        d.position = d.position.relative_n(d.rotation.rotate(Direction::West), -6);
        d.rotation = d.rotation.rotated(Rotation::Clockwise90);
    }
    fn traverse_inner_turn(&mut self, d: &mut PlacementData) {
        d.position = d.position.relative_n(d.rotation.rotate(Direction::South), 6);
        d.position = d.position.relative_n(d.rotation.rotate(Direction::East), 8);
        d.rotation = d.rotation.rotated(Rotation::CounterClockwise90);
    }
    /// vanilla: `traverseOuterWalls` (the end direction is the initial heading).
    #[allow(clippy::too_many_arguments)]
    fn traverse_outer_walls(&mut self, d: &mut PlacementData, g: &Grid, mut dir: Direction, sx: i32, sy: i32, ex: i32, ey: i32) {
        let (mut x, mut y) = (sx, sy);
        let end_dir = dir;
        // vanilla is a do/while; a malformed grid could loop forever, so bound it generously
        for _ in 0..10_000 {
            if !is_house(g, x + dir.step_x(), y + dir.step_z()) {
                self.traverse_turn(d);
                dir = dir.clockwise();
                if x != ex || y != ey || end_dir != dir {
                    self.traverse_wall_piece(d);
                }
            } else if is_house(g, x + dir.step_x() + dir.counter_clockwise().step_x(), y + dir.step_z() + dir.counter_clockwise().step_z())
            {
                self.traverse_inner_turn(d);
                x += dir.step_x();
                y += dir.step_z();
                dir = dir.counter_clockwise();
            } else {
                x += dir.step_x();
                y += dir.step_z();
                if x != ex || y != ey || end_dir != dir {
                    self.traverse_wall_piece(d);
                }
            }
            if x == ex && y == ey && end_dir == dir {
                return;
            }
        }
        eprintln!("mc-worldgen: woodland mansion wall traversal did not terminate");
    }

    fn grid_pos(&self, origin: BlockPos, rotation: Rotation, x: i32, y: i32) -> BlockPos {
        origin
            .relative_n(rotation.rotate(Direction::South), 8 + (y - self.start_y) * 8)
            .relative_n(rotation.rotate(Direction::East), (x - self.start_x) * 8)
    }

    /// vanilla: `createRoof`.
    fn create_roof(&mut self, origin: BlockPos, rotation: Rotation, g: &Grid, above: Option<&Grid>) {
        let r = |d: Direction| rotation.rotate(d);
        let cw90 = rotation.rotated(Rotation::Clockwise90);
        let cw180 = rotation.rotated(Rotation::Clockwise180);
        let ccw90 = rotation.rotated(Rotation::CounterClockwise90);
        for y in 0..g.h {
            for x in 0..g.w {
                let p = self.grid_pos(origin, rotation, x, y);
                let is_above = above.is_some_and(|a| is_house(a, x, y));
                if is_house(g, x, y) && !is_above {
                    self.add("roof", p.offset(0, 3, 0), rotation);
                    if !is_house(g, x + 1, y) {
                        self.add("roof_front", p.relative_n(r(Direction::East), 6), rotation);
                    }
                    if !is_house(g, x - 1, y) {
                        self.add("roof_front", p.relative_n(r(Direction::East), 0).relative_n(r(Direction::South), 7), cw180);
                    }
                    if !is_house(g, x, y - 1) {
                        self.add("roof_front", p.relative_n(r(Direction::West), 1), ccw90);
                    }
                    if !is_house(g, x, y + 1) {
                        self.add("roof_front", p.relative_n(r(Direction::East), 6).relative_n(r(Direction::South), 6), cw90);
                    }
                }
            }
        }
        if let Some(a) = above {
            for y in 0..g.h {
                for x in 0..g.w {
                    let p = self.grid_pos(origin, rotation, x, y);
                    if !(is_house(g, x, y) && is_house(a, x, y)) {
                        continue;
                    }
                    if !is_house(g, x + 1, y) {
                        self.add("small_wall", p.relative_n(r(Direction::East), 7), rotation);
                    }
                    if !is_house(g, x - 1, y) {
                        self.add("small_wall", p.relative_n(r(Direction::West), 1).relative_n(r(Direction::South), 6), cw180);
                    }
                    if !is_house(g, x, y - 1) {
                        self.add("small_wall", p.relative_n(r(Direction::West), 0).relative_n(r(Direction::North), 1), ccw90);
                    }
                    if !is_house(g, x, y + 1) {
                        self.add("small_wall", p.relative_n(r(Direction::East), 6).relative_n(r(Direction::South), 7), cw90);
                    }
                    if !is_house(g, x + 1, y) {
                        if !is_house(g, x, y - 1) {
                            self.add("small_wall_corner", p.relative_n(r(Direction::East), 7).relative_n(r(Direction::North), 2), rotation);
                        }
                        if !is_house(g, x, y + 1) {
                            self.add("small_wall_corner", p.relative_n(r(Direction::East), 8).relative_n(r(Direction::South), 7), cw90);
                        }
                    }
                    if !is_house(g, x - 1, y) {
                        if !is_house(g, x, y - 1) {
                            self.add("small_wall_corner", p.relative_n(r(Direction::West), 2).relative_n(r(Direction::North), 1), ccw90);
                        }
                        if !is_house(g, x, y + 1) {
                            self.add("small_wall_corner", p.relative_n(r(Direction::West), 1).relative_n(r(Direction::South), 8), cw180);
                        }
                    }
                }
            }
        }
        for y in 0..g.h {
            for x in 0..g.w {
                let p = self.grid_pos(origin, rotation, x, y);
                let is_above = above.is_some_and(|a| is_house(a, x, y));
                if !is_house(g, x, y) || is_above {
                    continue;
                }
                if !is_house(g, x + 1, y) {
                    let p2 = p.relative_n(r(Direction::East), 6);
                    if !is_house(g, x, y + 1) {
                        self.add("roof_corner", p2.relative_n(r(Direction::South), 6), rotation);
                    } else if is_house(g, x + 1, y + 1) {
                        self.add("roof_inner_corner", p2.relative_n(r(Direction::South), 5), rotation);
                    }
                    if !is_house(g, x, y - 1) {
                        self.add("roof_corner", p2, ccw90);
                    } else if is_house(g, x + 1, y - 1) {
                        self.add("roof_inner_corner", p.relative_n(r(Direction::East), 9).relative_n(r(Direction::North), 2), cw90);
                    }
                }
                if !is_house(g, x - 1, y) {
                    let p6 = p.relative_n(r(Direction::East), 0).relative_n(r(Direction::South), 0);
                    if !is_house(g, x, y + 1) {
                        self.add("roof_corner", p6.relative_n(r(Direction::South), 6), cw90);
                    } else if is_house(g, x - 1, y + 1) {
                        self.add("roof_inner_corner", p6.relative_n(r(Direction::South), 8).relative_n(r(Direction::West), 3), ccw90);
                    }
                    if !is_house(g, x, y - 1) {
                        self.add("roof_corner", p6, cw180);
                    } else if is_house(g, x - 1, y - 1) {
                        self.add("roof_inner_corner", p6.relative_n(r(Direction::South), 1), cw180);
                    }
                }
            }
        }
    }

    /// vanilla: `addRoom1x1`.
    fn room_1x1(&mut self, room_pos: BlockPos, rotation: Rotation, door: Option<Direction>, floor: usize) {
        let mut piece_rot = Rotation::None;
        let mut name = get_1x1(floor, self.random);
        if door != Some(Direction::East) {
            match door {
                Some(Direction::North) => piece_rot = piece_rot.rotated(Rotation::CounterClockwise90),
                Some(Direction::West) => piece_rot = piece_rot.rotated(Rotation::Clockwise180),
                Some(Direction::South) => piece_rot = piece_rot.rotated(Rotation::Clockwise90),
                _ => name = get_1x1_secret(self.random),
            }
        }
        let o = zero_position_with_transform(BlockPos::new(1, 0, 0), Mirror::None, piece_rot, 7, 7);
        let rot2 = piece_rot.rotated(rotation);
        let o2 = rot_pos(o, rotation);
        self.add(&name, room_pos.offset(o2.x, 0, o2.z), rot2);
    }

    /// vanilla: `addRoom1x2`.
    fn room_1x2(
        &mut self,
        room_pos: BlockPos,
        rotation: Rotation,
        room_dir: Option<Direction>,
        door: Direction,
        floor: usize,
        stairs: bool,
    ) {
        use Direction::*;
        let r = |d: Direction| rotation.rotate(d);
        let cw90 = rotation.rotated(Rotation::Clockwise90);
        let cw180 = rotation.rotated(Rotation::Clockwise180);
        let ccw90 = rotation.rotated(Rotation::CounterClockwise90);
        let Some(room_dir) = room_dir else { return };
        match (door, room_dir) {
            (East, South) => {
                let n = get_1x2_side(floor, self.random, stairs);
                self.add(&n, room_pos.relative_n(r(East), 1), rotation);
            }
            (East, North) => {
                let n = get_1x2_side(floor, self.random, stairs);
                self.add_m(&n, room_pos.relative_n(r(East), 1).relative_n(r(South), 6), rotation, Mirror::LeftRight);
            }
            (West, North) => {
                let n = get_1x2_side(floor, self.random, stairs);
                self.add(&n, room_pos.relative_n(r(East), 7).relative_n(r(South), 6), cw180);
            }
            (West, South) => {
                let n = get_1x2_side(floor, self.random, stairs);
                self.add_m(&n, room_pos.relative_n(r(East), 7), rotation, Mirror::FrontBack);
            }
            (South, East) => {
                let n = get_1x2_side(floor, self.random, stairs);
                self.add_m(&n, room_pos.relative_n(r(East), 1), cw90, Mirror::LeftRight);
            }
            (South, West) => {
                let n = get_1x2_side(floor, self.random, stairs);
                self.add(&n, room_pos.relative_n(r(East), 7), cw90);
            }
            (North, West) => {
                let n = get_1x2_side(floor, self.random, stairs);
                self.add_m(&n, room_pos.relative_n(r(East), 7).relative_n(r(South), 6), cw90, Mirror::FrontBack);
            }
            (North, East) => {
                let n = get_1x2_side(floor, self.random, stairs);
                self.add(&n, room_pos.relative_n(r(East), 1).relative_n(r(South), 6), ccw90);
            }
            (South, North) => {
                let n = get_1x2_front(floor, self.random, stairs);
                self.add(&n, room_pos.relative_n(r(East), 1).relative_n(r(North), 8), rotation);
            }
            (North, South) => {
                let n = get_1x2_front(floor, self.random, stairs);
                self.add(&n, room_pos.relative_n(r(East), 7).relative_n(r(South), 14), cw180);
            }
            (West, East) => {
                let n = get_1x2_front(floor, self.random, stairs);
                self.add(&n, room_pos.relative_n(r(East), 15), cw90);
            }
            (East, West) => {
                let n = get_1x2_front(floor, self.random, stairs);
                self.add(&n, room_pos.relative_n(r(West), 7).relative_n(r(South), 6), ccw90);
            }
            (Up, East) => {
                let n = get_1x2_secret(floor, self.random);
                self.add(&n, room_pos.relative_n(r(East), 15), cw90);
            }
            (Up, South) => {
                let n = get_1x2_secret(floor, self.random);
                self.add(&n, room_pos.relative_n(r(East), 1).relative_n(r(North), 0), rotation);
            }
            _ => {}
        }
    }

    /// vanilla: `addRoom2x2`.
    fn room_2x2(&mut self, room_pos: BlockPos, rotation: Rotation, room_dir: Direction, door: Direction, floor: usize) {
        use Direction::*;
        let (mut east, mut south, mut rot, mut mirror) = (0, 0, rotation, Mirror::None);
        match (door, room_dir) {
            (East, South) => east = -7,
            (East, North) => {
                east = -7;
                south = 6;
                mirror = Mirror::LeftRight;
            }
            (North, East) => {
                east = 1;
                south = 14;
                rot = rotation.rotated(Rotation::CounterClockwise90);
            }
            (North, West) => {
                east = 7;
                south = 14;
                rot = rotation.rotated(Rotation::CounterClockwise90);
                mirror = Mirror::LeftRight;
            }
            (South, West) => {
                east = 7;
                south = -8;
                rot = rotation.rotated(Rotation::Clockwise90);
            }
            (South, East) => {
                east = 1;
                south = -8;
                rot = rotation.rotated(Rotation::Clockwise90);
                mirror = Mirror::LeftRight;
            }
            (West, North) => {
                east = 15;
                south = 6;
                rot = rotation.rotated(Rotation::Clockwise180);
            }
            (West, South) => {
                east = 15;
                mirror = Mirror::FrontBack;
            }
            _ => {}
        }
        let n = get_2x2(floor, self.random);
        let p = room_pos.relative_n(rotation.rotate(East), east).relative_n(rotation.rotate(South), south);
        self.add_m(&n, p, rot, mirror);
    }

    /// vanilla: `createMansion`.
    fn create_mansion(&mut self, origin: BlockPos, rotation: Rotation, m: &MansionGrid) {
        let mut data = PlacementData { rotation, position: origin, wall_type: "wall_flat" };
        // entrance
        let west = data.rotation.rotate(Direction::West);
        self.add("entrance", data.position.relative_n(west, 9), data.rotation);
        data.position = data.position.relative_n(data.rotation.rotate(Direction::South), 16);
        let mut second = PlacementData { rotation: data.rotation, position: data.position.offset(0, 8, 0), wall_type: "wall_window" };
        self.start_x = m.entrance_x + 1;
        self.start_y = m.entrance_y + 1;
        let (end_x, end_y) = (m.entrance_x + 1, m.entrance_y);
        let (sx, sy) = (self.start_x, self.start_y);
        self.traverse_outer_walls(&mut data, &m.base, Direction::South, sx, sy, end_x, end_y);
        self.traverse_outer_walls(&mut second, &m.base, Direction::South, sx, sy, end_x, end_y);
        let mut third = PlacementData { rotation: data.rotation, position: data.position.offset(0, 19, 0), wall_type: "wall_window" };
        'done: for y in 0..m.third.h {
            for x in (0..m.third.w).rev() {
                if is_house(&m.third, x, y) {
                    third.position = third.position.relative_n(rotation.rotate(Direction::South), 8 + (y - self.start_y) * 8);
                    third.position = third.position.relative_n(rotation.rotate(Direction::East), (x - self.start_x) * 8);
                    self.traverse_wall_piece(&mut third);
                    self.traverse_outer_walls(&mut third, &m.third, Direction::South, x, y, x, y);
                    break 'done;
                }
            }
        }
        self.create_roof(origin.offset(0, 16, 0), rotation, &m.base, Some(&m.third));
        self.create_roof(origin.offset(0, 27, 0), rotation, &m.third, None);
        let r = |d: Direction| rotation.rotate(d);
        for floor in 0..3usize {
            let floor_origin = origin.offset(0, 8 * floor as i32 + if floor == 2 { 3 } else { 0 }, 0);
            let rooms = &m.floor_rooms[floor];
            let grid = if floor == 2 { &m.third } else { &m.base };
            let south_piece = if floor == 0 { "carpet_south_1" } else { "carpet_south_2" };
            let west_piece = if floor == 0 { "carpet_west_1" } else { "carpet_west_2" };
            let corridor = |x: i32, y: i32| grid.get(x, y) == CORRIDOR || rooms.get(x, y) & ROOM_CORRIDOR_FLAG == ROOM_CORRIDOR_FLAG;
            for y in 0..grid.h {
                for x in 0..grid.w {
                    if grid.get(x, y) != CORRIDOR {
                        continue;
                    }
                    let p = floor_origin
                        .relative_n(r(Direction::South), 8 + (y - self.start_y) * 8)
                        .relative_n(r(Direction::East), (x - self.start_x) * 8);
                    self.add("corridor_floor", p, rotation);
                    if corridor(x, y - 1) {
                        self.add("carpet_north", p.relative_n(r(Direction::East), 1).offset(0, 1, 0), rotation);
                    }
                    if corridor(x + 1, y) {
                        self.add(
                            "carpet_east",
                            p.relative_n(r(Direction::South), 1).relative_n(r(Direction::East), 5).offset(0, 1, 0),
                            rotation,
                        );
                    }
                    if corridor(x, y + 1) {
                        self.add(south_piece, p.relative_n(r(Direction::South), 5).relative_n(r(Direction::West), 1), rotation);
                    }
                    if corridor(x - 1, y) {
                        self.add(west_piece, p.relative_n(r(Direction::West), 1).relative_n(r(Direction::North), 1), rotation);
                    }
                }
            }
            let wall_piece = if floor == 0 { "indoors_wall_1" } else { "indoors_wall_2" };
            let door_piece = if floor == 0 { "indoors_door_1" } else { "indoors_door_2" };
            for y in 0..grid.h {
                for x in 0..grid.w {
                    let third_start = floor == 2 && grid.get(x, y) == START_ROOM;
                    if grid.get(x, y) != ROOM && !third_start {
                        continue;
                    }
                    let data = rooms.get(x, y);
                    let room_type = data & ROOM_TYPE_MASK;
                    let room_id = data & ROOM_ID_MASK;
                    let third_start2 = third_start && data & ROOM_CORRIDOR_FLAG == ROOM_CORRIDOR_FLAG;
                    let mut doors = Vec::new();
                    if data & ROOM_DOOR_FLAG == ROOM_DOOR_FLAG {
                        for d in Direction::HORIZONTAL {
                            if grid.get(x + d.step_x(), y + d.step_z()) == CORRIDOR {
                                doors.push(d);
                            }
                        }
                    }
                    let door = if !doors.is_empty() {
                        Some(doors[self.random.next_int_bound(doors.len() as i32) as usize])
                    } else if data & ROOM_ORIGIN_FLAG == ROOM_ORIGIN_FLAG {
                        Some(Direction::Up)
                    } else {
                        None
                    };
                    let room_pos = floor_origin
                        .relative_n(r(Direction::South), 8 + (y - self.start_y) * 8)
                        .relative_n(r(Direction::East), -1 + (x - self.start_x) * 8);
                    let pick = |d: Direction| if door == Some(d) { door_piece } else { wall_piece };
                    if is_house(grid, x - 1, y) && !m.is_room_id(x - 1, y, floor, room_id) {
                        self.add(pick(Direction::West), room_pos, rotation);
                    }
                    if grid.get(x + 1, y) == CORRIDOR && !third_start2 {
                        self.add(pick(Direction::East), room_pos.relative_n(r(Direction::East), 8), rotation);
                    }
                    if is_house(grid, x, y + 1) && !m.is_room_id(x, y + 1, floor, room_id) {
                        let p = room_pos.relative_n(r(Direction::South), 7).relative_n(r(Direction::East), 7);
                        self.add(pick(Direction::South), p, rotation.rotated(Rotation::Clockwise90));
                    }
                    if grid.get(x, y - 1) == CORRIDOR && !third_start2 {
                        let p = room_pos.relative_n(r(Direction::North), 1).relative_n(r(Direction::East), 7);
                        self.add(pick(Direction::North), p, rotation.rotated(Rotation::Clockwise90));
                    }
                    if room_type == ROOM_1X1 {
                        self.room_1x1(room_pos, rotation, door, floor);
                    } else if room_type == ROOM_1X2
                        && let Some(door) = door
                    {
                        let room_dir = m.room_1x2_direction(x, y, floor, room_id);
                        let stairs = data & ROOM_STAIRS_FLAG == ROOM_STAIRS_FLAG;
                        self.room_1x2(room_pos, rotation, room_dir, door, floor, stairs);
                    } else if room_type == ROOM_2X2
                        && let Some(door) = door
                        && door != Direction::Up
                    {
                        let mut room_dir = door.clockwise();
                        if !m.is_room_id(x + room_dir.step_x(), y + room_dir.step_z(), floor, room_id) {
                            room_dir = room_dir.opposite();
                        }
                        self.room_2x2(room_pos, rotation, room_dir, door, floor);
                    } else if room_type == ROOM_2X2 && door == Some(Direction::Up) {
                        let name = "2x2_s1";
                        self.add_m(name, room_pos.relative_n(r(Direction::East), 1), rotation, Mirror::None);
                    }
                }
            }
        }
    }
}

/// vanilla: `WoodlandMansionStructure.findGenerationPoint`.
pub fn find_generation_point<'s>(ctx: &mut GenCtx<'_>) -> Option<GenerationStub<'s>> {
    let (bx, bz) = ((ctx.chunk.x << 4) + 7, (ctx.chunk.z << 4) + 7);
    if !ctx.could_valid_biome_exist_in_terrain_column(bx, bz) {
        return None;
    }
    let rotation = Rotation::random(&mut ctx.random);
    let start = ctx.lowest_y_in_5by5(bx, bz, rotation);
    if start.y < 60 {
        return None;
    }
    Some(GenerationStub {
        position: start,
        pieces: StubPieces::Deferred(Box::new(move |ctx: &mut GenCtx<'_>| {
            let grid = MansionGrid::new(&mut ctx.random);
            let mut placer = PiecePlacer { tm: &ctx.g.reg.templates, random: &mut ctx.random, start_x: 0, start_y: 0, pieces: Vec::new() };
            placer.create_mansion(start, rotation, &grid);
            placer.pieces
        })),
    })
}

/// vanilla: `WoodlandMansionPiece.handleDataMarker`. Mob markers record the entity; the number
/// of allays comes from the level random in vanilla (not reproducible), mcrs places one.
pub fn handle_data_marker(
    marker: &str,
    pos: BlockPos,
    rotation: Rotation,
    level: &mut dyn StructureLevel,
    random: &mut dyn Rng,
    chunk_bb: BoundingBox,
) {
    if let Some(dir) = marker.strip_prefix("Chest") {
        let mut chest = default_state("minecraft:chest");
        let face = match dir {
            "West" => Some(Direction::West),
            "East" => Some(Direction::East),
            "South" => Some(Direction::South),
            "North" => Some(Direction::North),
            _ => None,
        };
        if let Some(f) = face {
            chest = with_dir(chest, "facing", rotation.rotate(f));
        }
        create_chest_at(level, chunk_bb, random, pos, "minecraft:chests/woodland_mansion", Some(chest));
        return;
    }
    let id = match marker {
        "Mage" => "minecraft:evoker",
        "Warrior" => "minecraft:vindicator",
        "Group of Allays" => "minecraft:allay",
        _ => return,
    };
    let mut e = mc_nbt::Compound::new();
    put(&mut e, "id", id);
    e.insert("Pos".into(), mc_nbt::Tag::List(mc_nbt::List::Double(vec![pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5])));
    e.insert("Rotation".into(), mc_nbt::Tag::List(mc_nbt::List::Float(vec![0.0, 0.0])));
    put(&mut e, "PersistenceRequired", true);
    level.add_entity(e);
    level.set_block(pos, mc_data::BlockState::AIR, 2);
}

/// vanilla: `WoodlandMansionStructure.afterPlace` (cobblestone foundation under the mansion).
pub fn after_place(pieces: &[StructurePiece], level: &mut dyn StructureLevel, chunk_bb: BoundingBox) {
    let Some(bb) = crate::structure::piece::pieces_bounding_box(pieces) else { return };
    let min_y = level.min_y();
    let y_start = bb.min_y;
    let cobble = default_state("minecraft:cobblestone");
    for x in chunk_bb.min_x..=chunk_bb.max_x {
        for z in chunk_bb.min_z..=chunk_bb.max_z {
            let p = BlockPos::new(x, y_start, z);
            if level.is_empty_block(p) || !bb.is_inside_pos(p) || !pieces.iter().any(|pc| pc.frame.bb.is_inside_pos(p)) {
                continue;
            }
            let mut y = y_start - 1;
            while y > min_y {
                let q = BlockPos::new(x, y, z);
                if !level.is_empty_block(q) && !crate::structure::block::liquid(level.block_state(q)) {
                    break;
                }
                level.set_block(q, cobble, 2);
                y -= 1;
            }
        }
    }
}
