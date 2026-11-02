//! vanilla `PortalShape` (nether portal frames) and `NetherPortalBlock` (shape updates).
//!
//! OWNERSHIP: agent B. Portal *travel* (`Portal.getPortalDestination`, `PortalForcer`) is
//! agent D's / A's (dimension change + entity); zombified piglin spawning from portal random
//! ticks is agent A's.

use mc_data::BlockState;
use mc_protocol::types::{BlockPos, Direction};

use crate::block::PosExt;
use crate::block::ids as B;
use crate::block::props;
use crate::block::tags::TagKey;
use crate::block::{BlockBehaviour, flags};
use crate::game::ctx::Ctx;
use crate::physics::Axis;

static NETHER_PORTAL_FRAME: TagKey = TagKey::new("minecraft:nether_portal_frame");

/// vanilla `PortalShape`
#[derive(Clone, Copy, Debug)]
pub struct PortalShape {
    pub axis: Axis,
    pub right_dir: Direction,
    pub portal_blocks: i32,
    pub bottom_left: BlockPos,
    pub width: i32,
    pub height: i32,
}

fn is_frame(s: BlockState) -> bool {
    NETHER_PORTAL_FRAME.state(s)
}

/// vanilla `PortalShape.isEmpty`
fn is_empty(s: BlockState) -> bool {
    s.is_air() || crate::block::tags::keys::FIRE.state(s) || s.block() == B::NETHER_PORTAL
}

fn moved(p: BlockPos, d: Direction, n: i32) -> BlockPos {
    let (dx, dy, dz) = d.offset();
    BlockPos::new(p.x + dx * n, p.y + dy * n, p.z + dz * n)
}

impl PortalShape {
    /// vanilla `PortalShape.findAnyShape`
    pub fn find_any(ctx: &Ctx, pos: BlockPos, axis: Axis) -> PortalShape {
        let right_dir = if axis == Axis::X { Direction::West } else { Direction::South };
        let Some(bottom_left) = calculate_bottom_left(ctx, right_dir, pos) else {
            return PortalShape { axis, right_dir, portal_blocks: 0, bottom_left: pos, width: 0, height: 0 };
        };
        let width = calculate_width(ctx, bottom_left, right_dir);
        if width == 0 {
            return PortalShape { axis, right_dir, portal_blocks: 0, bottom_left, width: 0, height: 0 };
        }
        let mut count = 0;
        let height = calculate_height(ctx, bottom_left, right_dir, width, &mut count);
        PortalShape { axis, right_dir, portal_blocks: count, bottom_left, width, height }
    }
    /// vanilla `findPortalShape` with the preferred axis first
    pub fn find(ctx: &Ctx, pos: BlockPos, preferred: Axis, valid: impl Fn(&PortalShape) -> bool) -> Option<PortalShape> {
        let first = Self::find_any(ctx, pos, preferred);
        if valid(&first) {
            return Some(first);
        }
        let other = if preferred == Axis::X { Axis::Z } else { Axis::X };
        Some(Self::find_any(ctx, pos, other)).filter(|s| valid(s))
    }
    /// vanilla `findEmptyPortalShape`
    pub fn find_empty(ctx: &Ctx, pos: BlockPos, preferred: Axis) -> Option<PortalShape> {
        Self::find(ctx, pos, preferred, |s| s.is_valid() && s.portal_blocks == 0)
    }
    pub fn is_valid(&self) -> bool {
        (2..=21).contains(&self.width) && (3..=21).contains(&self.height)
    }
    pub fn is_complete(&self) -> bool {
        self.is_valid() && self.portal_blocks == self.width * self.height
    }
    /// vanilla `createPortalBlocks` (flags 18, `betweenClosed` order: x, y, z)
    pub fn create_portal_blocks(&self, ctx: &mut Ctx) {
        let axis = if self.axis == Axis::X { "x" } else { "z" };
        let portal = props::AXIS.with_str(B::NETHER_PORTAL.default_state(), axis);
        let a = self.bottom_left;
        let b = moved(moved(a, Direction::Up, self.height - 1), self.right_dir, self.width - 1);
        let (x0, x1) = (a.x.min(b.x), a.x.max(b.x));
        let (y0, y1) = (a.y.min(b.y), a.y.max(b.y));
        let (z0, z1) = (a.z.min(b.z), a.z.max(b.z));
        for z in z0..=z1 {
            for y in y0..=y1 {
                for x in x0..=x1 {
                    ctx.set_block(BlockPos::new(x, y, z), portal, flags::UPDATE_CLIENTS | flags::UPDATE_KNOWN_SHAPE);
                }
            }
        }
    }
}

fn calculate_bottom_left(ctx: &Ctx, right_dir: Direction, mut pos: BlockPos) -> Option<BlockPos> {
    let min_y = ctx.level.dim.min_y.max(pos.y - 21);
    while pos.y > min_y && is_empty(ctx.block_state(pos.below())) {
        pos = pos.below();
    }
    let left = right_dir.opposite();
    let edge = distance_until_edge_above_frame(ctx, pos, left) - 1;
    if edge < 0 {
        return None;
    }
    Some(moved(pos, left, edge))
}

fn calculate_width(ctx: &Ctx, bottom_left: BlockPos, right_dir: Direction) -> i32 {
    let w = distance_until_edge_above_frame(ctx, bottom_left, right_dir);
    if !(2..=21).contains(&w) { 0 } else { w }
}

fn distance_until_edge_above_frame(ctx: &Ctx, pos: BlockPos, dir: Direction) -> i32 {
    for width in 0..=21 {
        let p = moved(pos, dir, width);
        let s = ctx.block_state(p);
        if !is_empty(s) {
            return if is_frame(s) { width } else { 0 };
        }
        if !is_frame(ctx.block_state(p.below())) {
            return 0;
        }
    }
    0
}

fn calculate_height(ctx: &Ctx, bottom_left: BlockPos, right_dir: Direction, width: i32, count: &mut i32) -> i32 {
    let h = distance_until_top(ctx, bottom_left, right_dir, width, count);
    if !(3..=21).contains(&h) || !has_top_frame(ctx, bottom_left, right_dir, width, h) { 0 } else { h }
}

fn has_top_frame(ctx: &Ctx, bottom_left: BlockPos, right_dir: Direction, width: i32, height: i32) -> bool {
    (0..width).all(|i| is_frame(ctx.block_state(moved(moved(bottom_left, Direction::Up, height), right_dir, i))))
}

fn distance_until_top(ctx: &Ctx, bottom_left: BlockPos, right_dir: Direction, width: i32, count: &mut i32) -> i32 {
    for height in 0..21 {
        let row = moved(bottom_left, Direction::Up, height);
        if !is_frame(ctx.block_state(moved(row, right_dir, -1))) {
            return height;
        }
        if !is_frame(ctx.block_state(moved(row, right_dir, width))) {
            return height;
        }
        for i in 0..width {
            let s = ctx.block_state(moved(row, right_dir, i));
            if !is_empty(s) {
                return height;
            }
            if s.block() == B::NETHER_PORTAL {
                *count += 1;
            }
        }
    }
    21
}

/// vanilla `BaseFireBlock.onPlace` portal branch: `findEmptyPortalShape(level, pos, X)` →
/// `createPortalBlocks`. Returns true if a portal was created.
pub fn try_create_portal(ctx: &mut Ctx, pos: BlockPos) -> bool {
    match PortalShape::find_empty(ctx, pos, Axis::X) {
        Some(shape) => {
            shape.create_portal_blocks(ctx);
            true
        }
        None => false,
    }
}

/// vanilla `NetherPortalBlock` (shape updates; travel and piglin spawning are other agents').
pub struct NetherPortal;
pub static NETHER_PORTAL: NetherPortal = NetherPortal;

impl BlockBehaviour for NetherPortal {
    fn class_name(&self) -> &'static str {
        "NetherPortalBlock"
    }
    fn update_shape(
        &self,
        state: BlockState,
        ctx: &mut Ctx,
        pos: BlockPos,
        dir: Direction,
        _np: BlockPos,
        neighbor: BlockState,
    ) -> BlockState {
        use crate::block::shapes::DirExt;
        let update_axis = dir.axis();
        let axis = if props::AXIS.str(state) == Some("z") { Axis::Z } else { Axis::X };
        let wrong_axis = axis != update_axis && update_axis != Axis::Y;
        if wrong_axis || neighbor.block() == B::NETHER_PORTAL || PortalShape::find_any(ctx, pos, axis).is_complete() {
            state
        } else {
            BlockState::AIR
        }
    }
    fn drops(&self, _s: BlockState, _ctx: &mut Ctx, _p: BlockPos, _t: &crate::item::ItemStack) -> Vec<crate::item::ItemStack> {
        Vec::new()
    }
    /// vanilla NetherPortalBlock.entityInside → Entity.setAsInsidePortal
    fn entity_inside(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, entity: crate::block::EntityRef<'_>) {
        use crate::entity::portal::{PortalKind, entity_inside_portal, player_inside_portal};
        match entity {
            crate::block::EntityRef::Player(i) => player_inside_portal(ctx, i, PortalKind::Nether, pos),
            crate::block::EntityRef::Entity(e) => entity_inside_portal(e, PortalKind::Nether, pos),
        }
    }
}

/// vanilla `EndPortalBlock` (entering the End; the way back from the End is not implemented).
pub struct EndPortal;
pub static END_PORTAL: EndPortal = EndPortal;

impl BlockBehaviour for EndPortal {
    fn class_name(&self) -> &'static str {
        "EndPortalBlock"
    }
    /// vanilla EndPortalBlock.entityInside
    fn entity_inside(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, entity: crate::block::EntityRef<'_>) {
        use crate::entity::portal::{PortalKind, entity_inside_portal, player_inside_portal};
        match entity {
            crate::block::EntityRef::Player(i) => player_inside_portal(ctx, i, PortalKind::End, pos),
            crate::block::EntityRef::Entity(e) => entity_inside_portal(e, PortalKind::End, pos),
        }
    }
    fn drops(&self, _s: BlockState, _ctx: &mut Ctx, _p: BlockPos, _t: &crate::item::ItemStack) -> Vec<crate::item::ItemStack> {
        Vec::new()
    }
}
