//! vanilla `updateShape` of `StairBlock`, `FenceBlock`, `IronBarsBlock` (bars and panes),
//! `WallBlock` and `ChestBlock`, written against [`StructureLevel`]; `feature::shape::update_shape`
//! (the single entry point for every class) tries these first.

use std::collections::HashMap;
use std::sync::OnceLock;

use mc_data::{Block, BlockState};

use super::block::{face_sturdy_at, get_dir, with};
use super::geom::{Axis, BlockPos, Direction};
use super::level::{ScheduledTick, StructureLevel};
use super::processor::tag_contains;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class {
    Stair,
    Fence,
    Bars,
    Wall,
    Chest,
}

/// Class of interest, chain contains `LeavesBlock`, chain contains `FenceGateBlock`.
type ClassInfo = (Option<Class>, bool, bool);

/// Block → [`ClassInfo`].
fn classes() -> &'static HashMap<Block, ClassInfo> {
    static M: OnceLock<HashMap<Block, ClassInfo>> = OnceLock::new();
    M.get_or_init(|| {
        let mut m = HashMap::new();
        for (name, chain) in crate::feature::block_classes::BLOCK_CLASSES {
            let Some(b) = Block::from_name(&format!("minecraft:{name}")) else { continue };
            let words: Vec<&str> = chain.split_whitespace().collect();
            let class = words.iter().find_map(|w| match *w {
                "StairBlock" => Some(Class::Stair),
                "FenceBlock" => Some(Class::Fence),
                "IronBarsBlock" => Some(Class::Bars),
                "WallBlock" => Some(Class::Wall),
                "ChestBlock" => Some(Class::Chest),
                _ => None,
            });
            m.insert(b, (class, words.contains(&"LeavesBlock"), words.contains(&"FenceGateBlock")));
        }
        m
    })
}

fn class_of(s: BlockState) -> Option<Class> {
    classes().get(&s.block()).and_then(|c| c.0)
}

/// vanilla: `Block.isExceptionForConnection`.
fn exception_for_connection(s: BlockState) -> bool {
    let leaves = classes().get(&s.block()).is_some_and(|c| c.1);
    leaves
        || ["minecraft:barrier", "minecraft:carved_pumpkin", "minecraft:jack_o_lantern", "minecraft:melon", "minecraft:pumpkin"]
            .iter()
            .any(|n| super::block::is(s, n))
        || tag_contains("minecraft:shulker_boxes", s)
}

/// vanilla: `FenceGateBlock.connectsToDirection` (false for other blocks).
fn gate_connects(s: BlockState, d: Direction) -> bool {
    classes().get(&s.block()).is_some_and(|c| c.2) && get_dir(s, "facing").is_some_and(|f| f.axis() == d.clockwise().axis())
}

fn dir_name(d: Direction) -> &'static str {
    d.name()
}

fn waterlog_tick(level: &mut dyn StructureLevel, s: BlockState, pos: BlockPos) {
    if s.get("waterlogged") == Some("true") {
        level.schedule_tick(ScheduledTick { pos, kind: "minecraft:water".into(), delay: 5 });
    }
}

/// `updateShape` for the classes handled here; `None` for every other block.
pub fn update_shape(
    level: &mut dyn StructureLevel,
    s: BlockState,
    pos: BlockPos,
    d: Direction,
    npos: BlockPos,
    ns: BlockState,
) -> Option<BlockState> {
    let class = class_of(s)?;
    if class == Class::Chest && s.block().name().contains("copper_chest") {
        // CopperChestBlock connects by the copper_chests tag and re-blocks the result
        crate::feature::unimplemented_dyn("updateShape", "CopperChestBlock");
    }
    waterlog_tick(level, s, pos);
    let horizontal = d.axis() != Axis::Y;
    Some(match class {
        Class::Stair => {
            if horizontal {
                with(s, "shape", stairs_shape(level, s, pos))
            } else {
                s
            }
        }
        Class::Fence => {
            if horizontal {
                let o = d.opposite();
                let solid = face_sturdy_at(ns, o, npos);
                let same = tag_contains("minecraft:fences", ns)
                    && tag_contains("minecraft:wooden_fences", ns) == tag_contains("minecraft:wooden_fences", s.block().default_state());
                let connects = (!exception_for_connection(ns) && solid) || same || gate_connects(ns, o);
                with(s, dir_name(d), if connects { "true" } else { "false" })
            } else {
                s
            }
        }
        Class::Bars => {
            if horizontal {
                let solid = face_sturdy_at(ns, d.opposite(), npos);
                let attaches =
                    (!exception_for_connection(ns) && solid) || class_of(ns) == Some(Class::Bars) || tag_contains("minecraft:walls", ns);
                with(s, dir_name(d), if attaches { "true" } else { "false" })
            } else {
                s
            }
        }
        Class::Wall => match d {
            Direction::Down => s,
            Direction::Up => {
                let conn = |k: &str| s.get(k) != Some("none");
                wall_state(s, npos, ns, conn("north"), conn("east"), conn("south"), conn("west"))
            }
            _ => {
                let o = d.opposite();
                let connects = |n: BlockState| {
                    tag_contains("minecraft:walls", n)
                        || (!exception_for_connection(n) && face_sturdy_at(n, o, npos))
                        || class_of(n) == Some(Class::Bars)
                        || gate_connects(n, o)
                };
                let side = |dd: Direction, k: &str| if d == dd { connects(ns) } else { s.get(k) != Some("none") };
                let (n, e, so, w) = (
                    side(Direction::North, "north"),
                    side(Direction::East, "east"),
                    side(Direction::South, "south"),
                    side(Direction::West, "west"),
                );
                let above = pos.above();
                let above_state = level.block_state(above);
                wall_state(s, above, above_state, n, e, so, w)
            }
        },
        Class::Chest => {
            let connected = |c: BlockState| {
                let f = get_dir(c, "facing").unwrap_or(Direction::North);
                if c.get("type") == Some("left") { f.clockwise() } else { f.counter_clockwise() }
            };
            if ns.block() == s.block() && horizontal {
                let nt = ns.get("type").unwrap_or("single");
                if s.get("type") == Some("single") && nt != "single" && s.get("facing") == ns.get("facing") && connected(ns) == d.opposite()
                {
                    with(s, "type", if nt == "left" { "right" } else { "left" })
                } else {
                    s
                }
            } else if connected(s) == d {
                with(s, "type", "single")
            } else {
                s
            }
        }
    })
}

fn is_stairs(s: BlockState) -> bool {
    class_of(s) == Some(Class::Stair)
}

/// vanilla: `StairBlock.getStairsShape`.
fn stairs_shape(level: &mut dyn StructureLevel, s: BlockState, pos: BlockPos) -> &'static str {
    let facing = get_dir(s, "facing").unwrap_or(Direction::North);
    let half = s.get("half");
    let can_take = |level: &mut dyn StructureLevel, n: Direction| {
        let ns = level.block_state(pos.relative(n));
        !(is_stairs(ns) && ns.get("facing") == s.get("facing") && ns.get("half") == half)
    };
    let behind = level.block_state(pos.relative(facing));
    if is_stairs(behind) && behind.get("half") == half {
        let bf = get_dir(behind, "facing").unwrap_or(Direction::North);
        if bf.axis() != facing.axis() && can_take(level, bf.opposite()) {
            return if bf == facing.counter_clockwise() { "outer_left" } else { "outer_right" };
        }
    }
    let front = level.block_state(pos.relative(facing.opposite()));
    if is_stairs(front) && front.get("half") == half {
        let ff = get_dir(front, "facing").unwrap_or(Direction::North);
        if ff.axis() != facing.axis() && can_take(level, ff) {
            return if ff == facing.counter_clockwise() { "inner_left" } else { "inner_right" };
        }
    }
    "straight"
}

/// The collision boxes of `above` touching its bottom face cover `rect` (x0, z0, x1, z1 in 1/16).
fn covered(above: BlockState, at: BlockPos, rect: [f64; 4]) -> bool {
    let r = [rect[0] / 16.0, rect[1] / 16.0, rect[2] / 16.0, rect[3] / 16.0];
    super::block::collision_rect_covered_down(above, at, r)
}

/// vanilla: `WallBlock.updateShape(level, state, topPos, topNeighbour, n, e, s, w)`.
#[allow(clippy::too_many_arguments)]
fn wall_state(s: BlockState, top: BlockPos, top_state: BlockState, n: bool, e: bool, so: bool, w: bool) -> BlockState {
    let side = |connects: bool, rect: [f64; 4]| {
        if !connects {
            "none"
        } else if covered(top_state, top, rect) {
            "tall"
        } else {
            "low"
        }
    };
    let st = with(s, "north", side(n, [7.0, 0.0, 9.0, 9.0]));
    let st = with(st, "east", side(e, [7.0, 7.0, 16.0, 9.0]));
    let st = with(st, "south", side(so, [7.0, 7.0, 9.0, 16.0]));
    let st = with(st, "west", side(w, [0.0, 7.0, 9.0, 9.0]));
    // shouldRaisePost
    let top_post = class_of(top_state) == Some(Class::Wall) && top_state.get("up") == Some("true");
    let up = if top_post {
        true
    } else {
        let none = |k: &str| st.get(k) == Some("none");
        let (nn, sn, wn, en) = (none("north"), none("south"), none("west"), none("east"));
        let has_corner = !((!nn || !sn || !wn || !en) && nn == sn && wn == en);
        if has_corner {
            true
        } else {
            let tall = |k: &str| st.get(k) == Some("tall");
            let high = (tall("north") && tall("south")) || (tall("east") && tall("west"));
            if high {
                false
            } else {
                tag_contains("minecraft:wall_post_override", top_state) || covered(top_state, top, [7.0, 7.0, 9.0, 9.0])
            }
        }
    };
    with(st, "up", if up { "true" } else { "false" })
}
