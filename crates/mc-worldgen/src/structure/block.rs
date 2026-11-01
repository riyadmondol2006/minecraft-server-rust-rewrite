//! Block-state helpers used by structures: `BlockState.rotate` / `BlockState.mirror` (every
//! vanilla `Block.rotate`/`mirror` override, expressed over properties and verified against the
//! vanilla table for all states), shape predicates and small property utilities.

use std::sync::OnceLock;

use mc_data::{Block, BlockState};

use super::geom::{Axis, Direction, FrontAndTop, Mirror, Rotation};

/// `Block.byName` for vanilla ids; panics only for names that are not vanilla blocks (callers pass
/// literals).
pub fn block(name: &str) -> Block {
    Block::from_name(name).unwrap_or_else(|| panic!("unknown vanilla block {name}"))
}

/// `Blocks.X.defaultBlockState()`.
pub fn default_state(name: &str) -> BlockState {
    block(name).default_state()
}

/// Parse a literal vanilla state, e.g. `minecraft:oak_stairs[facing=east]`.
pub fn state(s: &str) -> BlockState {
    BlockState::parse(s).unwrap_or_else(|| panic!("bad block state literal {s}"))
}

/// `state.setValue(prop, value)`; returns the state unchanged if the property is absent.
pub fn with(s: BlockState, prop: &str, value: &str) -> BlockState {
    s.with(prop, value).unwrap_or(s)
}

pub fn get_dir(s: BlockState, prop: &str) -> Option<Direction> {
    s.get(prop).and_then(Direction::from_name)
}

pub fn with_dir(s: BlockState, prop: &str, d: Direction) -> BlockState {
    with(s, prop, d.name())
}

pub fn is(s: BlockState, name: &str) -> bool {
    s.block() == block(name)
}

fn swap_props(s: BlockState, a: &str, b: &str) -> BlockState {
    match (s.get(a), s.get(b)) {
        (Some(va), Some(vb)) => with(with(s, a, vb), b, va),
        _ => s,
    }
}

/// Blocks whose `north/east/south/west` properties are not rotated (no `rotate` override).
fn nesw_static(b: Block) -> bool {
    static SET: OnceLock<[Block; 2]> = OnceLock::new();
    SET.get_or_init(|| [block("minecraft:fire"), block("minecraft:chorus_plant")]).contains(&b)
}

/// Blocks with a horizontal `facing` but no `mirror` override (anvils extend `FallingBlock`).
fn mirror_static(b: Block) -> bool {
    matches!(b.name(), "minecraft:anvil" | "minecraft:chipped_anvil" | "minecraft:damaged_anvil")
}

fn rail_shape_rotate(shape: &str, f: impl Fn(Direction) -> Direction) -> Option<&'static str> {
    let parse = |t: &str| Direction::from_name(t);
    if let Some(d) = shape.strip_prefix("ascending_") {
        return Some(match f(parse(d)?) {
            Direction::East => "ascending_east",
            Direction::West => "ascending_west",
            Direction::North => "ascending_north",
            Direction::South => "ascending_south",
            _ => return None,
        });
    }
    let (a, b) = shape.split_once('_')?;
    let (a, b) = (f(parse(a)?), f(parse(b)?));
    let has = |d| a == d || b == d;
    Some(if has(Direction::North) && has(Direction::South) {
        "north_south"
    } else if has(Direction::East) && has(Direction::West) {
        "east_west"
    } else if has(Direction::South) && has(Direction::East) {
        "south_east"
    } else if has(Direction::South) && has(Direction::West) {
        "south_west"
    } else if has(Direction::North) && has(Direction::West) {
        "north_west"
    } else {
        "north_east"
    })
}

fn nesw_rotate(s: BlockState, r: Rotation) -> BlockState {
    let (n, e, so, w) = (s.get("north"), s.get("east"), s.get("south"), s.get("west"));
    let (Some(n), Some(e), Some(so), Some(w)) = (n, e, so, w) else { return s };
    let (nn, ne, ns, nw) = match r {
        Rotation::Clockwise180 => (so, w, n, e),
        Rotation::CounterClockwise90 => (e, so, w, n),
        Rotation::Clockwise90 => (w, n, e, so),
        Rotation::None => return s,
    };
    let s = with(s, "north", nn);
    let s = with(s, "east", ne);
    let s = with(s, "south", ns);
    with(s, "west", nw)
}

/// vanilla: `BlockState.rotate(Rotation)`.
pub fn rotate(s: BlockState, r: Rotation) -> BlockState {
    if r == Rotation::None {
        return s;
    }
    let mut out = s;
    if let Some(d) = get_dir(s, "facing") {
        out = with_dir(out, "facing", r.rotate(d));
    }
    if let Some(a) = s.get("axis")
        && matches!(r, Rotation::Clockwise90 | Rotation::CounterClockwise90)
    {
        let na = match a {
            "x" => "z",
            "z" => "x",
            o => o,
        };
        out = with(out, "axis", na);
    }
    if let Some(v) = s.get("rotation").and_then(|v| v.parse::<i32>().ok()) {
        out = with(out, "rotation", &r.rotate_steps(v, 16).to_string());
    }
    if s.get("north").is_some() && !nesw_static(s.block()) {
        out = nesw_rotate(out, r);
    }
    if let Some(o) = s.get("orientation").and_then(FrontAndTop::parse) {
        let n = FrontAndTop { front: r.rotate(o.front), top: r.rotate(o.top) };
        out = with(out, "orientation", &n.name());
    }
    if let Some(shape) = s.get("shape")
        && s.get("facing").is_none()
        && let Some(ns) = rail_shape_rotate(shape, |d| r.rotate(d))
    {
        out = with(out, "shape", ns);
    }
    out
}

/// vanilla: `BlockState.mirror(Mirror)`.
pub fn mirror(s: BlockState, m: Mirror) -> BlockState {
    if m == Mirror::None {
        return s;
    }
    // StairBlock.mirror: shape swaps on LEFT_RIGHT; FRONT_BACK keeps inner shapes (vanilla quirk).
    if let (Some(d), Some(shape)) = (get_dir(s, "facing"), s.get("shape"))
        && s.get("half").is_some()
        && matches!(shape, "straight" | "inner_left" | "inner_right" | "outer_left" | "outer_right")
    {
        let along = match m {
            Mirror::LeftRight => d.axis() == Axis::Z,
            Mirror::FrontBack => d.axis() == Axis::X,
            Mirror::None => false,
        };
        if !along {
            return s;
        }
        let rotated = rotate(s, Rotation::Clockwise180);
        let new_shape = match (m, shape) {
            (_, "outer_left") => "outer_right",
            (_, "outer_right") => "outer_left",
            (Mirror::LeftRight, "inner_left") => "inner_right",
            (Mirror::LeftRight, "inner_right") => "inner_left",
            (_, sh) => sh,
        };
        return with(rotated, "shape", new_shape);
    }
    let mut out = s;
    if mirror_static(s.block()) {
        return s;
    }
    if let Some(d) = get_dir(s, "facing") {
        // HorizontalDirectionalBlock & co: `state.rotate(mirror.getRotation(facing))`.
        out = rotate(out, m.rotation_for(d));
        if s.get("hinge").is_some() {
            let h = if out.get("hinge") == Some("left") { "right" } else { "left" };
            out = with(out, "hinge", h);
        }
        return out;
    }
    if let Some(v) = s.get("rotation").and_then(|v| v.parse::<i32>().ok()) {
        out = with(out, "rotation", &m.mirror_steps(v, 16).to_string());
    }
    if s.get("north").is_some() && !nesw_static(s.block()) {
        out = match m {
            Mirror::LeftRight => swap_props(out, "north", "south"),
            Mirror::FrontBack => swap_props(out, "east", "west"),
            Mirror::None => out,
        };
    }
    if let Some(o) = s.get("orientation").and_then(FrontAndTop::parse) {
        let n = FrontAndTop { front: m.mirror(o.front), top: m.mirror(o.top) };
        out = with(out, "orientation", &n.name());
    }
    if let Some(shape) = s.get("shape")
        && let Some(ns) = rail_shape_rotate(shape, |d| m.mirror(d))
    {
        out = with(out, "shape", ns);
    }
    out
}

/// `BlockState.isAir()`.
#[inline]
pub fn is_air(s: BlockState) -> bool {
    s.is_air()
}

/// `BlockStateBase.liquid()` (water, lava and bubble columns).
pub fn liquid(s: BlockState) -> bool {
    static L: OnceLock<[Block; 3]> = OnceLock::new();
    L.get_or_init(|| [block("minecraft:water"), block("minecraft:lava"), block("minecraft:bubble_column")]).contains(&s.block())
}

/// Union of axis-aligned boxes covers the unit cube (`Block.isShapeFullBlock`).
pub fn boxes_full(boxes: &[mc_data::Aabb]) -> bool {
    if boxes.is_empty() {
        return false;
    }
    if boxes.iter().any(|b| b.min == [0.0; 3] && b.max == [1.0; 3]) {
        return true;
    }
    // Coordinate compression over the box corners, then check every cell is covered.
    let mut cs: [Vec<f64>; 3] = Default::default();
    for (a, c) in cs.iter_mut().enumerate() {
        c.push(0.0);
        c.push(1.0);
        for b in boxes {
            c.push(b.min[a].clamp(0.0, 1.0));
            c.push(b.max[a].clamp(0.0, 1.0));
        }
        c.sort_by(|x, y| x.partial_cmp(y).unwrap());
        c.dedup();
    }
    for xi in 0..cs[0].len() - 1 {
        for yi in 0..cs[1].len() - 1 {
            for zi in 0..cs[2].len() - 1 {
                let mid = [(cs[0][xi] + cs[0][xi + 1]) / 2.0, (cs[1][yi] + cs[1][yi + 1]) / 2.0, (cs[2][zi] + cs[2][zi + 1]) / 2.0];
                let covered = boxes.iter().any(|b| (0..3).all(|a| b.min[a] <= mid[a] && mid[a] <= b.max[a]));
                if !covered {
                    return false;
                }
            }
        }
    }
    true
}

/// `state.isCollisionShapeFullBlock(EmptyBlockGetter, ZERO)`.
pub fn collision_full(s: BlockState) -> bool {
    boxes_full(s.collision_shapes())
}

/// `Block.isShapeFullBlock(state.getShape(EmptyBlockGetter, ZERO))` (outline shape).
pub fn outline_full(s: BlockState) -> bool {
    boxes_full(s.outline_shapes())
}

/// `state.isSolidRender()`.
pub fn solid_render(s: BlockState) -> bool {
    s.physical().solid_render
}

/// `Block.hasDynamicShape()` (blocks built with `Properties.dynamicShape()`).
pub fn has_dynamic_shape(s: BlockState) -> bool {
    static SET: OnceLock<Vec<Block>> = OnceLock::new();
    SET.get_or_init(|| {
        let mut v: Vec<Block> = [
            "minecraft:moving_piston",
            "minecraft:scaffolding",
            "minecraft:bamboo",
            "minecraft:pointed_dripstone",
            "minecraft:sulfur_spike",
            "minecraft:powder_snow",
            "minecraft:shulker_box",
        ]
        .iter()
        .filter_map(|n| Block::from_name(n))
        .collect();
        for c in [
            "white",
            "orange",
            "magenta",
            "light_blue",
            "yellow",
            "lime",
            "pink",
            "gray",
            "light_gray",
            "cyan",
            "purple",
            "blue",
            "brown",
            "green",
            "red",
            "black",
        ] {
            if let Some(b) = Block::from_name(&format!("minecraft:{c}_shulker_box")) {
                v.push(b);
            }
        }
        v
    })
    .contains(&s.block())
}

/// `state.isFaceSturdy(EmptyBlockGetter, ZERO, UP)` — the support shape covers the top face.
pub fn top_face_sturdy(s: BlockState) -> bool {
    face_sturdy(s, Direction::Up)
}

/// `block instanceof LiquidBlockContainer` (waterloggable blocks plus kelp and seagrass).
pub fn is_liquid_container(s: BlockState) -> bool {
    if s.get("waterlogged").is_some() {
        return true;
    }
    matches!(s.block().name(), "minecraft:kelp" | "minecraft:kelp_plant" | "minecraft:seagrass" | "minecraft:tall_seagrass")
}

/// `Block.withPropertiesOf(other)`: copy every property `other` shares with this block.
pub fn with_properties_of(target: Block, other: BlockState) -> BlockState {
    let mut s = target.default_state();
    for (k, v) in other.properties() {
        if let Some(n) = s.with(k, v) {
            s = n;
        }
    }
    s
}

fn face_rect_covered(s: BlockState, d: Direction, rect: [f64; 4], pos: (i32, i32, i32)) -> bool {
    boxes_cover_face(s.support_shapes_at(pos.0, pos.1, pos.2), d, rect)
}

/// `WallBlock.isCovered(above.getCollisionShape(level, pos).getFaceShape(DOWN), test)`: the
/// collision boxes touching the block's bottom face cover `rect` (x0, z0, x1, z1).
pub fn collision_rect_covered_down(s: BlockState, p: super::geom::BlockPos, rect: [f64; 4]) -> bool {
    boxes_cover_face(s.collision_shapes_at(p.x, p.y, p.z), Direction::Down, rect)
}

/// `Block.isFaceFull(state.getCollisionShape(level, pos), direction)`.
pub fn collision_face_full(s: BlockState, d: Direction, p: super::geom::BlockPos) -> bool {
    boxes_cover_face(s.collision_shapes_at(p.x, p.y, p.z), d, [0.0, 0.0, 1.0, 1.0])
}

fn boxes_cover_face(shapes: impl Iterator<Item = mc_data::Aabb>, d: Direction, rect: [f64; 4]) -> bool {
    use super::geom::Axis;
    // Boxes touching the face, projected onto the face plane as (u0, v0, u1, v1).
    let (axis, at_max) = match d {
        Direction::Down => (1, false),
        Direction::Up => (1, true),
        Direction::North => (2, false),
        Direction::South => (2, true),
        Direction::West => (0, false),
        Direction::East => (0, true),
    };
    let (ua, va) = match d.axis() {
        Axis::Y => (0, 2),
        Axis::Z => (0, 1),
        Axis::X => (2, 1),
    };
    let boxes: Vec<[f64; 4]> = shapes
        .filter(|b| if at_max { b.max[axis] >= 1.0 } else { b.min[axis] <= 0.0 })
        .map(|b| [b.min[ua], b.min[va], b.max[ua], b.max[va]])
        .collect();
    if boxes.is_empty() {
        return false;
    }
    let mut us = vec![rect[0], rect[2]];
    let mut vs = vec![rect[1], rect[3]];
    for b in &boxes {
        us.extend([b[0].clamp(rect[0], rect[2]), b[2].clamp(rect[0], rect[2])]);
        vs.extend([b[1].clamp(rect[1], rect[3]), b[3].clamp(rect[1], rect[3])]);
    }
    us.sort_by(|a, b| a.partial_cmp(b).unwrap());
    vs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    us.dedup();
    vs.dedup();
    for ui in 0..us.len() - 1 {
        for vi in 0..vs.len() - 1 {
            let (mu, mv) = ((us[ui] + us[ui + 1]) / 2.0, (vs[vi] + vs[vi + 1]) / 2.0);
            if !boxes.iter().any(|b| b[0] <= mu && mu <= b[2] && b[1] <= mv && mv <= b[3]) {
                return false;
            }
        }
    }
    true
}

/// `state.isFaceSturdy(level, pos, direction)` (`SupportType.FULL`) from the support shape.
pub fn face_sturdy(s: BlockState, d: Direction) -> bool {
    face_rect_covered(s, d, [0.0, 0.0, 1.0, 1.0], (0, 0, 0))
}

/// [`face_sturdy`] at a position (offset blocks such as bamboo move their support shape).
pub fn face_sturdy_at(s: BlockState, d: Direction, p: super::geom::BlockPos) -> bool {
    face_rect_covered(s, d, [0.0, 0.0, 1.0, 1.0], (p.x, p.y, p.z))
}

/// `state.isFaceSturdy(level, pos, DOWN, SupportType.CENTER)` (the 2x2-pixel center).
pub fn center_support_down_shape(s: BlockState) -> bool {
    center_support_down_at(s, super::geom::BlockPos::ZERO)
}

pub fn center_support_down_at(s: BlockState, p: super::geom::BlockPos) -> bool {
    face_rect_covered(s, Direction::Down, [7.0 / 16.0, 7.0 / 16.0, 9.0 / 16.0, 9.0 / 16.0], (p.x, p.y, p.z))
}

/// `block instanceof FallingBlock`.
pub fn is_falling_block(s: BlockState) -> bool {
    let n = s.block().name();
    matches!(
        n,
        "minecraft:sand"
            | "minecraft:red_sand"
            | "minecraft:gravel"
            | "minecraft:anvil"
            | "minecraft:chipped_anvil"
            | "minecraft:damaged_anvil"
            | "minecraft:dragon_egg"
    ) || n.ends_with("_concrete_powder")
}
