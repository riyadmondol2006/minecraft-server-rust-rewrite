//! Portal travel: vanilla `Entity.setAsInsidePortal` / `handlePortal` (`PortalProcessor`),
//! `NetherPortalBlock.getPortalDestination` / `getExitPortal` / `createDimensionTransition`,
//! `PortalForcer` (POI search for an existing portal, `createPortal`), `BlockUtil
//! .getLargestRectangleAround`, `PortalShape.getRelativePosition` / `findCollisionFreePosition`,
//! and `EndPortalBlock.getPortalDestination` into the End (`EndPlatformFeature.createEndPlatform`).
//!
//! Gameplay code only marks entities as inside a portal and counts the portal time; when the time
//! is up it queues a [`Deferred`] and [`travel_player`] / [`travel_entity`] run with the whole
//! `Game` (the destination level, its POIs and chunks). Destination chunks are loaded
//! synchronously like vanilla's `getChunk` (the tick waits for the pipeline).
//!
//! OWNERSHIP: gameplay (entities).

use mc_data::BlockState;
use mc_protocol::types::{BlockPos, Direction, Vec3};
use mc_world::ChunkPos;

use crate::block::ids as B;
use crate::block::shapes::DirExt;
use crate::block::{flags, props};
use crate::game::Game;
use crate::game::ctx::{Ctx, Deferred};
use crate::physics::Axis;

/// Which vanilla `Portal` block an entity stands in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortalKind {
    Nether,
    End,
}

/// vanilla `PortalProcessor`
#[derive(Clone, Debug)]
pub struct PortalProcess {
    pub kind: PortalKind,
    pub entry: BlockPos,
    pub time: i32,
    pub inside_this_tick: bool,
}

impl PortalProcess {
    fn new(kind: PortalKind, entry: BlockPos) -> PortalProcess {
        PortalProcess { kind, entry, time: 0, inside_this_tick: true }
    }
    /// vanilla `processPortalTeleportation`
    fn process(&mut self, allowed: bool, transition_time: i32) -> bool {
        if self.inside_this_tick {
            self.inside_this_tick = false;
            if allowed {
                let t = self.time;
                self.time += 1;
                if t >= transition_time {
                    return true;
                }
            }
            return false;
        }
        // decayTick
        self.time = (self.time - 4).max(0);
        false
    }
    fn has_expired(&self) -> bool {
        self.time <= 0
    }
}

/// vanilla `Entity.setAsInsidePortal(portal, pos)` on a portal state + cooldown.
fn set_inside(process: &mut Option<PortalProcess>, cooldown: &mut i32, delay: i32, kind: PortalKind, pos: BlockPos) {
    if *cooldown > 0 {
        *cooldown = delay;
        return;
    }
    match process {
        Some(p) if p.kind == kind => {
            if !p.inside_this_tick {
                p.entry = pos;
                p.inside_this_tick = true;
            }
        }
        _ => *process = Some(PortalProcess::new(kind, pos)),
    }
}

/// `NetherPortalBlock.entityInside` / `EndPortalBlock.entityInside` for a player.
pub fn player_inside_portal(ctx: &mut Ctx, i: usize, kind: PortalKind, pos: BlockPos) {
    let p = &mut ctx.players[i];
    // vanilla canUsePortal(false): not a passenger, alive
    if p.combat.vehicle.is_some() || p.health <= 0.0 {
        return;
    }
    // Player.getDimensionChangingDelay = 10
    let c = &mut p.combat;
    set_inside(&mut c.portal, &mut c.portal_cooldown, 10, kind, pos);
}

/// `entityInside` of a portal block for a non-player entity.
pub fn entity_inside_portal(e: &mut crate::entity::EntityBase, kind: PortalKind, pos: BlockPos) {
    if e.vehicle.is_some() || !e.is_alive() {
        return;
    }
    let mut cd = e.portal_cooldown;
    set_inside(&mut e.portal, &mut cd, 300, kind, pos);
    e.portal_cooldown = cd;
}

/// vanilla `Portal.getPortalTransitionTime` for a player.
fn player_transition_time(ctx: &Ctx, i: usize, kind: PortalKind) -> i32 {
    match kind {
        PortalKind::Nether => {
            let rule = if ctx.players[i].abilities.invulnerable {
                "minecraft:players_nether_portal_creative_delay"
            } else {
                "minecraft:players_nether_portal_default_delay"
            };
            ctx.rule_int(rule).max(0)
        }
        PortalKind::End => 0,
    }
}

/// vanilla `Entity.handlePortal` for a player (start of `baseTick`).
pub fn handle_player_portal(ctx: &mut Ctx, i: usize) {
    {
        let c = &mut ctx.players[i].combat;
        if c.portal_cooldown > 0 {
            c.portal_cooldown -= 1;
        }
    }
    let Some(mut proc_) = ctx.players[i].combat.portal.take() else { return };
    let allowed = ctx.players[i].combat.vehicle.is_none() && ctx.players[i].health > 0.0;
    let time = player_transition_time(ctx, i, proc_.kind);
    if proc_.process(allowed, time) {
        // setPortalCooldown, then getPortalDestination + teleport (with the whole Game)
        ctx.players[i].combat.portal_cooldown = 10;
        let (kind, entry) = (proc_.kind, proc_.entry);
        ctx.players[i].combat.portal = Some(proc_);
        let player = ctx.players[i].profile.id;
        ctx.deferred.push(Deferred::Portal { player: Some(player), entity: None, level: ctx.li, kind, entry });
        return;
    }
    if !proc_.has_expired() {
        ctx.players[i].combat.portal = Some(proc_);
    }
}

/// vanilla `Entity.handlePortal` for a non-player entity (in its `baseTick`).
pub fn handle_entity_portal(ctx: &mut Ctx, e: &mut crate::entity::EntityBase) {
    let Some(mut proc_) = e.portal.take() else { return };
    let allowed = e.vehicle.is_none() && e.is_alive();
    if proc_.process(allowed, 0) {
        e.portal_cooldown = 300;
        let (kind, entry) = (proc_.kind, proc_.entry);
        e.portal = Some(proc_);
        ctx.deferred.push(Deferred::Portal { player: None, entity: Some(e.uuid), level: ctx.li, kind, entry });
        return;
    }
    if !proc_.has_expired() {
        e.portal = Some(proc_);
    }
}

// ---- geometry helpers ----------------------------------------------------------------------------

fn axis_get(p: BlockPos, a: Axis) -> i32 {
    match a {
        Axis::X => p.x,
        Axis::Y => p.y,
        Axis::Z => p.z,
    }
}

fn vec_get(v: Vec3, a: Axis) -> f64 {
    match a {
        Axis::X => v.x,
        Axis::Y => v.y,
        Axis::Z => v.z,
    }
}

fn relative(p: BlockPos, a: Axis, n: i32) -> BlockPos {
    match a {
        Axis::X => BlockPos::new(p.x + n, p.y, p.z),
        Axis::Y => BlockPos::new(p.x, p.y + n, p.z),
        Axis::Z => BlockPos::new(p.x, p.y, p.z + n),
    }
}

/// vanilla `BlockUtil.FoundRectangle`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FoundRectangle {
    pub min_corner: BlockPos,
    pub axis1_size: i32,
    pub axis2_size: i32,
}

/// vanilla `BlockUtil.getLargestRectangleAround`
pub fn largest_rectangle_around(
    center: BlockPos,
    axis1: Axis,
    limit1: i32,
    axis2: Axis,
    limit2: i32,
    test: &mut dyn FnMut(BlockPos) -> bool,
) -> FoundRectangle {
    let get_limit = |from: BlockPos, a: Axis, sign: i32, limit: i32, test: &mut dyn FnMut(BlockPos) -> bool| {
        let mut max = 0;
        let mut p = from;
        while max < limit {
            p = relative(p, a, sign);
            if !test(p) {
                break;
            }
            max += 1;
        }
        max
    };
    let neg1 = get_limit(center, axis1, -1, limit1, test);
    let pos1 = get_limit(center, axis1, 1, limit1, test);
    let n = (neg1 + 1 + pos1) as usize;
    let mut bounds = vec![(0i32, 0i32); n];
    bounds[neg1 as usize] = (get_limit(center, axis2, -1, limit2, test), get_limit(center, axis2, 1, limit2, test));
    let center_index2 = bounds[neg1 as usize].0;
    for i in 1..=neg1 {
        let last = bounds[(neg1 - (i - 1)) as usize];
        let c = relative(center, axis1, -i);
        bounds[(neg1 - i) as usize] = (get_limit(c, axis2, -1, last.0, test), get_limit(c, axis2, 1, last.1, test));
    }
    for i in 1..=pos1 {
        let last = bounds[(neg1 + i - 1) as usize];
        let c = relative(center, axis1, i);
        bounds[(neg1 + i) as usize] = (get_limit(c, axis2, -1, last.0, test), get_limit(c, axis2, 1, last.1, test));
    }
    let (mut min_axis1, mut min_axis2, mut size1, mut size2) = (0, 0, 0, 0);
    let mut columns = vec![0i32; n];
    let mut i3 = center_index2;
    while i3 >= 0 {
        for (i1, b) in bounds.iter().enumerate() {
            let min2 = center_index2 - b.0;
            let max2 = center_index2 + b.1;
            columns[i1] = if i3 < min2 || i3 > max2 { 0 } else { max2 + 1 - i3 };
        }
        let ((rmin, rmax), h) = max_rectangle_location(&columns);
        let new1 = 1 + rmax - rmin;
        if new1 * h > size1 * size2 {
            min_axis1 = rmin;
            min_axis2 = i3;
            size1 = new1;
            size2 = h;
        }
        i3 -= 1;
    }
    let corner = relative(relative(center, axis1, min_axis1 - neg1), axis2, min_axis2 - center_index2);
    FoundRectangle { min_corner: corner, axis1_size: size1, axis2_size: size2 }
}

/// vanilla `BlockUtil.getMaxRectangleLocation` (largest rectangle in a histogram).
fn max_rectangle_location(columns: &[i32]) -> ((i32, i32), i32) {
    let (mut max_start, mut max_end, mut max_height) = (0i32, 0i32, 0i32);
    let mut stack: Vec<i32> = vec![0];
    let mut column = 1;
    while column <= columns.len() as i32 {
        let height = if column == columns.len() as i32 { 0 } else { columns[column as usize] };
        while let Some(&top) = stack.last() {
            let stack_height = columns[top as usize];
            if height >= stack_height {
                stack.push(column);
                break;
            }
            stack.pop();
            let start = stack.last().map_or(0, |t| t + 1);
            if stack_height * (column - start) > max_height * (max_end - max_start) {
                max_end = column;
                max_start = start;
                max_height = stack_height;
            }
        }
        if stack.is_empty() {
            stack.push(column);
        }
        column += 1;
    }
    ((max_start, max_end - 1), max_height)
}

/// vanilla `BlockPos.spiralAround(center, radius, first, second)` (positions in order).
pub fn spiral_around(center: BlockPos, radius: i32, first: Direction, second: Direction) -> Vec<BlockPos> {
    let dirs = [first, second, first.opposite(), second.opposite()];
    let step = |p: BlockPos, d: Direction| {
        let (x, y, z) = d.offset();
        BlockPos::new(p.x + x, p.y + y, p.z + z)
    };
    let mut last = step(center, second);
    let legs = 4 * radius;
    let (mut leg, mut leg_size, mut leg_index) = (-1i32, 0i32, 0i32);
    let mut out = Vec::new();
    loop {
        let cur = step(last, dirs[((leg + 4) % 4) as usize]);
        last = cur;
        if leg_index >= leg_size {
            if leg >= legs {
                return out;
            }
            leg += 1;
            leg_index = 0;
            leg_size = leg / 2 + 1;
        }
        leg_index += 1;
        out.push(cur);
    }
}

/// vanilla `PortalShape.getRelativePosition(rectangle, axis, position, dimensions)`
pub fn relative_position(rect: FoundRectangle, axis: Axis, position: Vec3, width: f32, height: f32) -> Vec3 {
    let w = rect.axis1_size as f64 - width as f64;
    let h = rect.axis2_size as f64 - height as f64;
    let bottom = rect.min_corner;
    let right = if w > 0.0 {
        let start = axis_get(bottom, axis) as f64 + width as f64 / 2.0;
        ((vec_get(position, axis) - start) / w).clamp(0.0, 1.0)
    } else {
        0.5
    };
    let up = if h > 0.0 { ((position.y - bottom.y as f64) / h).clamp(0.0, 1.0) } else { 0.0 };
    let forward_axis = if axis == Axis::X { Axis::Z } else { Axis::X };
    let forward = vec_get(position, forward_axis) - (axis_get(bottom, forward_axis) as f64 + 0.5);
    Vec3::new(right, up, forward)
}

// ---- levels and chunks ---------------------------------------------------------------------------

/// Forced-area id used while a portal destination is loaded.
const PORTAL_FORCE_ID: u32 = 0x5054_4c00;

/// Load chunks of level `li` up to FULL synchronously (vanilla `getChunk` blocks the main thread
/// the same way). Returns false if they did not load within the deadline.
fn ensure_loaded(g: &mut Game, li: usize, x0: i32, z0: i32, x1: i32, z1: i32) -> bool {
    let all_loaded = |g: &Game| (x0..=x1).all(|x| (z0..=z1).all(|z| g.levels[li].is_loaded(ChunkPos::new(x, z))));
    if all_loaded(g) {
        return true;
    }
    g.levels[li].force_area(PORTAL_FORCE_ID, x0, z0, x1, z1);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !all_loaded(g) {
        if std::time::Instant::now() > deadline {
            tracing::error!("portal destination chunks [{x0}, {z0}]..[{x1}, {z1}] in {} did not load", g.levels[li].name);
            g.levels[li].unforce_area(PORTAL_FORCE_ID);
            return false;
        }
        g.chunk_tick();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    true
}

fn block_at(g: &Game, li: usize, p: BlockPos) -> BlockState {
    g.levels[li].get_block(p.x, p.y, p.z).unwrap_or(BlockState::AIR)
}

/// `DimensionType.coordinateScale` of a level (registry JSON).
fn coordinate_scale(g: &Game, li: usize) -> f64 {
    let ty = g.levels[li].dim.name.clone();
    g.shared
        .data
        .registries
        .get_json("minecraft:dimension_type", &ty)
        .and_then(|j| j.get("coordinate_scale"))
        .and_then(|v| v.as_f64())
        .unwrap_or(1.0)
}

/// `DimensionType.logicalHeight`
fn logical_height(g: &Game, li: usize) -> i32 {
    let ty = g.levels[li].dim.name.clone();
    g.shared
        .data
        .registries
        .get_json("minecraft:dimension_type", &ty)
        .and_then(|j| j.get("logical_height"))
        .and_then(|v| v.as_i64())
        .map(|v| v as i32)
        .unwrap_or(g.levels[li].dim.height as i32)
}

fn border_contains(g: &Game, li: usize, x: f64, z: f64) -> bool {
    let b = g.levels[li].border;
    x >= b.min_x && x < b.max_x && z >= b.min_z && z < b.max_z
}

/// vanilla `WorldBorder.clampToBounds(x, y, z)`
fn clamp_to_bounds(g: &Game, li: usize, x: f64, y: f64, z: f64) -> BlockPos {
    let b = g.levels[li].border;
    let cx = x.clamp(b.min_x, b.max_x - 9.999999747378752E-6);
    let cz = z.clamp(b.min_z, b.max_z - 9.999999747378752E-6);
    BlockPos::new(crate::physics::floor(cx), crate::physics::floor(y), crate::physics::floor(cz))
}

fn horizontal_axis(s: BlockState) -> Option<Axis> {
    if s.block() != B::NETHER_PORTAL {
        return None;
    }
    Some(if props::AXIS.str(s) == Some("z") { Axis::Z } else { Axis::X })
}

fn positive_dir(a: Axis) -> Direction {
    match a {
        Axis::X => Direction::East,
        Axis::Y => Direction::Up,
        Axis::Z => Direction::South,
    }
}

// ---- PortalForcer --------------------------------------------------------------------------------

/// vanilla `PortalForcer.findClosestPortalPosition`
fn find_closest_portal(g: &mut Game, to: usize, approx: BlockPos, to_nether: bool) -> Option<BlockPos> {
    let radius = if to_nether { 16 } else { 128 };
    let ty = crate::entity::poi::type_by_name("minecraft:nether_portal")?;
    let (min_sy, max_sy) = crate::entity::poi::section_range(&g.levels[to]);
    let ls = g.levels[to].storage.clone();
    let records =
        g.levels[to].poi.in_square(ls.as_ref(), min_sy, max_sy, &mut |t| t == ty, approx, radius, crate::entity::poi::Occupancy::Any);
    let mut cands: Vec<BlockPos> = records.into_iter().map(|r| r.pos).filter(|p| border_contains(g, to, p.x as f64, p.z as f64)).collect();
    let dist = |p: &BlockPos| {
        let (dx, dy, dz) = ((p.x - approx.x) as f64, (p.y - approx.y) as f64, (p.z - approx.z) as f64);
        dx * dx + dy * dy + dz * dz
    };
    // Stream.min(distSqr, then y): the first of equal keys in stream order wins (stable sort)
    cands.sort_by(|a, b| dist(a).total_cmp(&dist(b)).then(a.y.cmp(&b.y)));
    for p in cands {
        if !ensure_loaded(g, to, p.x >> 4, p.z >> 4, p.x >> 4, p.z >> 4) {
            continue;
        }
        if horizontal_axis(block_at(g, to, p)).is_some() {
            return Some(p);
        }
    }
    None
}

/// vanilla `PortalForcer.canPortalReplaceBlock`
fn can_portal_replace(g: &Game, li: usize, p: BlockPos) -> bool {
    let s = block_at(g, li, p);
    s.is_replaceable() && s.fluid().is_empty()
}

/// vanilla `PortalForcer.canHostFrame`
fn can_host_frame(g: &Game, li: usize, origin: BlockPos, dir: Direction, offset: i32) -> bool {
    let cw = dir.clock_wise();
    let (dx, _, dz) = dir.step();
    let (cx, _, cz) = cw.step();
    for width in -1..3 {
        for height in -1..4 {
            let p = BlockPos::new(origin.x + dx * width + cx * offset, origin.y + height, origin.z + dz * width + cz * offset);
            if height < 0 && !block_at(g, li, p).physical().solid {
                return false;
            }
            if height >= 0 && !can_portal_replace(g, li, p) {
                return false;
            }
        }
    }
    true
}

fn surface_height(g: &Game, li: usize, x: i32, z: i32) -> i32 {
    let min_y = g.levels[li].dim.min_y;
    g.levels[li]
        .chunks
        .get(&ChunkPos::new(x >> 4, z >> 4))
        .and_then(|c| {
            c.data
                .chunk
                .heightmap(mc_world::HeightmapType::MotionBlocking)
                .map(|h| min_y + h.get_relative((x & 15) as usize, (z & 15) as usize) as i32)
        })
        .unwrap_or(min_y)
}

/// vanilla `PortalForcer.createPortal(origin, axis)`
fn create_portal(g: &mut Game, to: usize, origin: BlockPos, axis: Axis) -> Option<FoundRectangle> {
    let dir = positive_dir(axis);
    let (dx, _, dz) = dir.step();
    // the spiral (radius 16) and frames reach 18 blocks from the origin
    if !ensure_loaded(g, to, (origin.x - 18) >> 4, (origin.z - 18) >> 4, (origin.x + 18) >> 4, (origin.z + 18) >> 4) {
        return None;
    }
    let min_y = g.levels[to].dim.min_y;
    let max_y = min_y + g.levels[to].dim.height as i32 - 1;
    let max_placeable = max_y.min(min_y + logical_height(g, to) - 1);
    let (mut full_d, mut full_p) = (-1.0f64, None::<BlockPos>);
    let (mut part_d, mut part_p) = (-1.0f64, None::<BlockPos>);
    let dist = |a: BlockPos, b: BlockPos| {
        let (x, y, z) = ((a.x - b.x) as f64, (a.y - b.y) as f64, (a.z - b.z) as f64);
        x * x + y * y + z * z
    };
    for column in spiral_around(origin, 16, Direction::East, Direction::South) {
        let height = max_placeable.min(surface_height(g, to, column.x, column.z));
        let moved = BlockPos::new(column.x + dx, column.y, column.z + dz);
        if !(border_contains(g, to, column.x as f64, column.z as f64) && border_contains(g, to, moved.x as f64, moved.z as f64)) {
            continue;
        }
        let mut y = height;
        while y >= min_y {
            let p = BlockPos::new(column.x, y, column.z);
            if can_portal_replace(g, to, p) {
                let first_empty = y;
                while y > min_y && can_portal_replace(g, to, BlockPos::new(column.x, y - 1, column.z)) {
                    y -= 1;
                }
                let delta = first_empty - y;
                if y + 4 <= max_placeable && (delta <= 0 || delta >= 3) {
                    let at = BlockPos::new(column.x, y, column.z);
                    if can_host_frame(g, to, at, dir, 0) {
                        let d = dist(origin, at);
                        if can_host_frame(g, to, at, dir, -1) && can_host_frame(g, to, at, dir, 1) && (full_d == -1.0 || full_d > d) {
                            full_d = d;
                            full_p = Some(at);
                        }
                        if full_d == -1.0 && (part_d == -1.0 || part_d > d) {
                            part_d = d;
                            part_p = Some(at);
                        }
                    }
                }
            }
            y -= 1;
        }
    }
    if full_d == -1.0 && part_d != -1.0 {
        full_p = part_p;
        full_d = part_d;
    }
    let mut ctx = g.ctx(to);
    let pos = if full_d == -1.0 {
        let min_start = (min_y + 1).max(70);
        let max_start = max_placeable - 9;
        if max_start < min_start {
            return None;
        }
        let b = ctx.level.border;
        let raw = (origin.x - dx, origin.y.clamp(min_start, max_start), origin.z - dz);
        let cx = (raw.0 as f64).clamp(b.min_x, b.max_x - 9.999999747378752E-6);
        let cz = (raw.2 as f64).clamp(b.min_z, b.max_z - 9.999999747378752E-6);
        let p = BlockPos::new(crate::physics::floor(cx), raw.1, crate::physics::floor(cz));
        let cw = dir.clock_wise();
        let (cwx, _, cwz) = cw.step();
        for bx in -1..2 {
            for w in 0..2 {
                for h in -1..3 {
                    let s = if h < 0 { B::OBSIDIAN.default_state() } else { BlockState::AIR };
                    let q = BlockPos::new(p.x + w * dx + bx * cwx, p.y + h, p.z + w * dz + bx * cwz);
                    ctx.set_block_and_update(q, s);
                }
            }
        }
        p
    } else {
        full_p?
    };
    for w in -1..3 {
        for h in -1..4 {
            if w == -1 || w == 2 || h == -1 || h == 3 {
                ctx.set_block_and_update(BlockPos::new(pos.x + w * dx, pos.y + h, pos.z + w * dz), B::OBSIDIAN.default_state());
            }
        }
    }
    let portal = props::AXIS.with_str(B::NETHER_PORTAL.default_state(), if axis == Axis::Z { "z" } else { "x" });
    for w in 0..2 {
        for h in 0..3 {
            ctx.set_block(
                BlockPos::new(pos.x + w * dx, pos.y + h, pos.z + w * dz),
                portal,
                flags::UPDATE_CLIENTS | flags::UPDATE_KNOWN_SHAPE,
            );
        }
    }
    Some(FoundRectangle { min_corner: pos, axis1_size: 2, axis2_size: 3 })
}

// ---- transitions ---------------------------------------------------------------------------------

/// The traveller as `getPortalDestination` sees it.
#[derive(Clone, Copy, Debug)]
struct Traveller {
    pos: Vec3,
    width: f32,
    height: f32,
    is_player: bool,
    spectator: bool,
}

/// A computed `TeleportTransition` (position, absolute rotation after the relatives).
#[derive(Clone, Copy, Debug)]
pub struct Transition {
    pub level: usize,
    pub pos: Vec3,
    /// `Some(yaw)` = absolute yaw; `None` + `yaw_add` = relative
    pub yaw: Option<f32>,
    pub yaw_add: f32,
}

/// vanilla `PortalShape.findCollisionFreePosition`: the target when the traveller's box is free
/// there (vanilla's `findFreePosition` returns the preferred centre then); otherwise the lowest
/// free height in the allowed one-block column (vanilla: the closest point of the free region).
fn collision_free_position(g: &Game, li: usize, bottom: Vec3, w: f32, h: f32) -> Vec3 {
    if w > 4.0 || h > 4.0 {
        return bottom;
    }
    let (w, h) = (w as f64, h as f64);
    let collides = |y: f64| {
        let bb = crate::physics::Aabb::new(bottom.x - w / 2.0, y, bottom.z - w / 2.0, bottom.x + w / 2.0, y + h, bottom.z + w / 2.0);
        let cctx = crate::physics::collide::CollisionContext { entity_bottom: Some(y), descending: false, is_player: false };
        let mut hit = false;
        crate::physics::collide::block_collisions(&g.levels[li], &bb, &cctx, |_, _| {
            hit = true;
            false
        });
        hit
    };
    if !collides(bottom.y) {
        return bottom;
    }
    let mut dy = 0.0;
    while dy <= 1.0 {
        if !collides(bottom.y + dy) {
            return Vec3::new(bottom.x, bottom.y + dy, bottom.z);
        }
        dy += 1.0 / 16.0;
    }
    bottom
}

/// vanilla `NetherPortalBlock.getPortalDestination` (+ `getExitPortal`,
/// `getDimensionTransitionFromExit`, `createDimensionTransition`).
fn nether_destination(g: &mut Game, from: usize, to: usize, entry: BlockPos, t: Traveller) -> Option<Transition> {
    let to_nether = g.levels[to].name == "minecraft:the_nether";
    let scale = coordinate_scale(g, from) / coordinate_scale(g, to);
    let approx = clamp_to_bounds(g, to, t.pos.x * scale, t.pos.y, t.pos.z * scale);
    let exit = match find_closest_portal(g, to, approx, to_nether) {
        Some(p) => {
            let s = block_at(g, to, p);
            let axis = horizontal_axis(s)?;
            largest_rectangle_around(p, axis, 21, Axis::Y, 21, &mut |q| block_at(g, to, q) == s)
        }
        None if !t.spectator => {
            let axis = horizontal_axis(block_at(g, from, entry)).unwrap_or(Axis::X);
            match create_portal(g, to, approx, axis) {
                Some(r) => r,
                None => {
                    tracing::error!("Unable to create a portal, likely target out of worldborder");
                    return None;
                }
            }
        }
        None => return None,
    };
    // getDimensionTransitionFromExit
    let entry_state = block_at(g, from, entry);
    let (portal_axis, offset) = match horizontal_axis(entry_state) {
        Some(axis) => {
            let area = largest_rectangle_around(entry, axis, 21, Axis::Y, 21, &mut |q| block_at(g, from, q) == entry_state);
            (axis, relative_position(area, axis, t.pos, t.width, t.height))
        }
        None => (Axis::X, Vec3::new(0.5, 0.0, 0.0)),
    };
    // createDimensionTransition
    let bottom_left = exit.min_corner;
    ensure_loaded(g, to, (bottom_left.x - 2) >> 4, (bottom_left.z - 2) >> 4, (bottom_left.x + 3) >> 4, (bottom_left.z + 3) >> 4);
    let exit_axis = horizontal_axis(block_at(g, to, bottom_left)).unwrap_or(Axis::X);
    let (width, height) = (exit.axis1_size as f64, exit.axis2_size as f64);
    let output_rotation = if portal_axis == exit_axis { 0.0 } else { 90.0 };
    let right = t.width as f64 / 2.0 + (width - t.width as f64) * offset.x;
    let up = (height - t.height as f64) * offset.y;
    let forward = 0.5 + offset.z;
    let x_aligned = exit_axis == Axis::X;
    let target = Vec3::new(
        bottom_left.x as f64 + if x_aligned { right } else { forward },
        bottom_left.y as f64 + up,
        bottom_left.z as f64 + if x_aligned { forward } else { right },
    );
    let pos = collision_free_position(g, to, target, t.width, t.height);
    Some(Transition { level: to, pos, yaw: None, yaw_add: output_rotation as f32 })
}

/// vanilla `EndPlatformFeature.createEndPlatform(level, origin, dropResources = true)`
fn create_end_platform(g: &mut Game, li: usize, origin: BlockPos) {
    let mut ctx = g.ctx(li);
    for dz in -2..=2 {
        for dx in -2..=2 {
            for dy in -1..3 {
                let p = BlockPos::new(origin.x + dx, origin.y + dy, origin.z + dz);
                let want = if dy == -1 { B::OBSIDIAN } else { B::AIR };
                if ctx.block_state(p).block() != want {
                    ctx.destroy_block(p, true, None, flags::UPDATE_LIMIT);
                    ctx.set_block_and_update(p, want.default_state());
                }
            }
        }
    }
}

/// vanilla `EndPortalBlock.getPortalDestination` into the End (the way back needs the respawn
/// logic of the credits flow and is reported unimplemented).
fn end_destination(g: &mut Game, from: usize, t: Traveller) -> Option<Transition> {
    if g.levels[from].name == "minecraft:the_end" {
        crate::entity::portal::once("end portal exit (credits + respawn) from the End");
        return None;
    }
    let to = g.level_index("minecraft:the_end")?;
    // ServerLevel.END_SPAWN_POINT (100, 50, 0), bottom centre
    let spawn = BlockPos::new(100, 50, 0);
    if !ensure_loaded(g, to, (spawn.x - 2) >> 4, (spawn.z - 2) >> 4, (spawn.x + 2) >> 4, (spawn.z + 2) >> 4) {
        return None;
    }
    create_end_platform(g, to, BlockPos::new(spawn.x, spawn.y - 1, spawn.z));
    let y = if t.is_player { spawn.y as f64 - 1.0 } else { spawn.y as f64 };
    // yaw absolute (Direction.WEST.toYRot() = 90), pitch relative (+0)
    Some(Transition { level: to, pos: Vec3::new(100.5, y, 0.5), yaw: Some(90.0), yaw_add: 0.0 })
}

fn once(what: &str) {
    static SEEN: parking_lot::Mutex<Vec<String>> = parking_lot::Mutex::new(Vec::new());
    let mut s = SEEN.lock();
    if !s.iter().any(|x| x == what) {
        s.push(what.to_owned());
        tracing::warn!("unimplemented: {what}");
    }
}

/// vanilla `Portal.getPortalDestination` for a traveller in level `from`.
fn destination(g: &mut Game, from: usize, kind: PortalKind, entry: BlockPos, t: Traveller) -> Option<Transition> {
    match kind {
        PortalKind::Nether => {
            let to_name = if g.levels[from].name == "minecraft:the_nether" { "minecraft:overworld" } else { "minecraft:the_nether" };
            let to = g.level_index(to_name)?;
            // ServerLevel.isAllowedToEnterPortal
            if to_name == "minecraft:the_nether" && !g.world.rules.bool("minecraft:allow_entering_nether_using_portals") {
                return None;
            }
            nether_destination(g, from, to, entry, t)
        }
        PortalKind::End => end_destination(g, from, t),
    }
}

/// [`Deferred::Portal`] for a player: compute the destination and teleport (vanilla
/// `teleportToPortalDestination` → `ServerPlayer.teleport`).
pub fn travel_player(g: &mut Game, player: uuid::Uuid, from: usize, kind: PortalKind, entry: BlockPos) {
    let Some(i) = g.players.iter().position(|p| p.profile.id == player) else { return };
    if g.players[i].level != from {
        return;
    }
    let p = &g.players[i];
    let bb = p.bounding_box();
    let t = Traveller {
        pos: p.pos,
        width: (bb.max[0] - bb.min[0]) as f32,
        height: (bb.max[1] - bb.min[1]) as f32,
        is_player: true,
        spectator: p.is_spectator(),
    };
    let Some(tr) = destination(g, from, kind, entry, t) else { return };
    let (y_rot, x_rot) = {
        let p = &g.players[i];
        (tr.yaw.unwrap_or(p.y_rot + tr.yaw_add), p.x_rot)
    };
    g.change_dimension(i, tr.level, tr.pos, y_rot, x_rot);
    // TeleportTransition.PLAY_PORTAL_SOUND (ServerPlayer: level event 1032 to the player only)
    if let Some(i) = g.players.iter().position(|p| p.profile.id == player) {
        g.players[i].send(&mc_protocol::packets::play::LevelEvent { kind: 1032, pos: BlockPos::new(0, 0, 0), data: 0, global: false });
    }
    g.levels[tr.level].unforce_area(PORTAL_FORCE_ID);
}

/// [`Deferred::Portal`] for an entity: vanilla `Entity.teleportCrossDimension` (a copy in the
/// new level, the old one removed with `CHANGED_DIMENSION`).
pub fn travel_entity(g: &mut Game, uuid: uuid::Uuid, from: usize, kind: PortalKind, entry: BlockPos) {
    let Some(h) = g.levels[from].entities.handle_of_uuid(&uuid) else { return };
    let Some(e) = g.levels[from].entities.get(h) else { return };
    if !e.base.passengers.is_empty() || e.base.vehicle.is_some() {
        once("portal travel of entities with passengers / vehicles");
        return;
    }
    let bb = e.base.bb();
    let t = Traveller {
        pos: e.base.pos,
        width: (bb.max[0] - bb.min[0]) as f32,
        height: (bb.max[1] - bb.min[1]) as f32,
        is_player: false,
        spectator: false,
    };
    let Some(tr) = destination(g, from, kind, entry, t) else { return };
    let (yaw, pitch) = match g.levels[from].entities.get(h) {
        Some(e) => (e.base.y_rot, e.base.x_rot),
        None => return,
    };
    let yaw = tr.yaw.unwrap_or(yaw + tr.yaw_add);
    move_entity_to_level(g, from, h, tr.level, tr.pos, yaw, pitch);
    g.levels[tr.level].unforce_area(PORTAL_FORCE_ID);
}

/// vanilla `Entity.teleport(TeleportTransition)` to another level for a non-player entity
/// (`teleportCrossDimension`): the entity is saved, removed from `from` (`CHANGED_DIMENSION`)
/// and a copy is loaded at `pos` / rotation in `to` with a new network id. Entities with
/// passengers or a vehicle are not moved (logged). Returns the new handle.
pub fn move_entity_to_level(
    g: &mut Game,
    from: usize,
    h: crate::entity::Handle,
    to: usize,
    pos: Vec3,
    yaw: f32,
    pitch: f32,
) -> Option<crate::entity::Handle> {
    let e = g.levels[from].entities.get(h)?;
    if !e.base.passengers.is_empty() || e.base.vehicle.is_some() {
        once("cross-dimension travel of entities with passengers / vehicles");
        return None;
    }
    let mut nbt = crate::entity::persist::save(e)?;
    {
        let mut ctx = g.ctx(from);
        ctx.remove_entity(h);
    }
    nbt.insert("Pos".into(), mc_nbt::Tag::List(mc_nbt::List::Double(vec![pos.x, pos.y, pos.z])));
    nbt.insert("Rotation".into(), mc_nbt::Tag::List(mc_nbt::List::Float(vec![yaw, pitch])));
    let mut ctx = g.ctx(to);
    let id = ctx.ids.allocate();
    let e = crate::entity::persist::load(&nbt, id, rand::random())?;
    ctx.add_fresh_entity(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spiral_matches_vanilla_order() {
        // BlockPos.spiralAround(origin, 1, EAST, SOUTH): centre, then the ring
        let s = spiral_around(BlockPos::new(0, 0, 0), 1, Direction::East, Direction::South);
        let got: Vec<(i32, i32)> = s.iter().map(|p| (p.x, p.z)).collect();
        assert_eq!(got, vec![(0, 0), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)]);
        let s = spiral_around(BlockPos::new(5, 64, -3), 16, Direction::East, Direction::South);
        assert_eq!(s.len(), 33 * 33);
        let mut uniq: Vec<(i32, i32)> = s.iter().map(|p| (p.x, p.z)).collect();
        uniq.sort();
        uniq.dedup();
        assert_eq!(uniq.len(), 33 * 33, "every column once");
    }

    #[test]
    fn largest_rectangle_of_a_portal() {
        // a 2×3 portal at x 0..1, y 0..2 (axis X), queried from its top-right block
        let inside = |p: BlockPos| (0..=1).contains(&p.x) && (0..=2).contains(&p.y) && p.z == 0;
        let r = largest_rectangle_around(BlockPos::new(1, 2, 0), Axis::X, 21, Axis::Y, 21, &mut |p| inside(p));
        assert_eq!(r, FoundRectangle { min_corner: BlockPos::new(0, 0, 0), axis1_size: 2, axis2_size: 3 });
        // an L shape: the bigger rectangle wins
        let l = |p: BlockPos| {
            p.z == 0 && ((0..=3).contains(&p.x) && (0..=1).contains(&p.y) || (0..=1).contains(&p.x) && (0..=4).contains(&p.y))
        };
        let r = largest_rectangle_around(BlockPos::new(0, 0, 0), Axis::X, 21, Axis::Y, 21, &mut |p| l(p));
        assert_eq!(r.axis1_size * r.axis2_size, 10);
        assert_eq!(max_rectangle_location(&[2, 1, 2]), ((0, 2), 1));
        assert_eq!(max_rectangle_location(&[1, 3, 3, 1]), ((1, 2), 3));
    }

    /// Light a portal, stand in it for the survival delay, arrive in the Nether next to a new
    /// exit portal (POI-registered), walk back in and come out of the first portal.
    #[test]
    fn nether_portal_round_trip() {
        use crate::block::testkit::{TestWorld, assert_state};
        let Some(mut w) = TestWorld::flat(2) else { return };
        let y = -60;
        let p = w.add_player("Traveller", (0.5, y as f64, 0.5), "survival");
        w.run(&format!("fill 0 {y} 4 3 {} 4 minecraft:obsidian", y + 4));
        w.run(&format!("fill 1 {} 4 2 {} 4 minecraft:air", y + 1, y + 3));
        w.give_main_hand(p, crate::item::ItemStack::of("minecraft:flint_and_steel", 1).unwrap());
        w.use_item_on(p, BlockPos::new(1, y, 4), Direction::Up);
        assert_state(&w, 1, y + 1, 4, "nether_portal[axis=x]");
        let nether = w.g.level_index("minecraft:the_nether").unwrap();
        // stand in the portal: entity_inside each tick, transition after the 80-tick delay
        let mut arrived = None;
        for t in 0..120 {
            w.g.players[p].pos = Vec3::new(1.5, (y + 1) as f64, 4.5);
            w.tick();
            {
                let mut ctx = w.g.ctx(w.g.players[p].level);
                crate::game::tick::player_do_tick(&mut ctx, p);
            }
            w.g.apply_deferred();
            if w.g.players[p].level == nether {
                arrived = Some(t);
                break;
            }
        }
        let t = arrived.expect("the player went to the Nether");
        assert!((79..=82).contains(&t), "survival delay (players_nether_portal_default_delay 80), took {t}");
        let at = w.g.players[p].pos;
        let below = BlockPos::new(crate::physics::floor(at.x), crate::physics::floor(at.y), crate::physics::floor(at.z));
        let s = w.g.levels[nether].get_block(below.x, below.y, below.z).unwrap();
        assert_eq!(s.block(), B::NETHER_PORTAL, "arrived inside the exit portal at {at:?}");
        assert!((at.x - 1.5 / 8.0).abs() < 20.0 && (at.z - 4.5 / 8.0).abs() < 20.0, "near the scaled position: {at:?}");
        // back: the overworld portal is found through its POI record
        let overworld = 0;
        let mut back = false;
        for t in 0..200 {
            // vanilla: standing in the exit portal keeps renewing the 10-tick portal cooldown;
            // step out for 20 ticks first
            w.g.players[p].pos = if t < 20 { Vec3::new(at.x, at.y + 6.0, at.z) } else { at };
            let li = w.g.players[p].level;
            {
                let mut ctx = w.g.ctx(li);
                crate::game::tick::tick_level(&mut ctx);
                crate::game::tick::player_do_tick(&mut ctx, p);
            }
            w.g.apply_deferred();
            if w.g.players[p].level == overworld {
                back = true;
                break;
            }
        }
        assert!(back, "the player came back");
        let home = w.g.players[p].pos;
        assert!(
            (1.0..=3.0).contains(&home.x) && (home.z - 4.5).abs() < 0.5 && (home.y - (y + 1) as f64).abs() < 1.0,
            "back in the first portal: {home:?}"
        );
    }

    #[test]
    fn relative_position_centres_the_player() {
        let rect = FoundRectangle { min_corner: BlockPos::new(10, 64, 5), axis1_size: 2, axis2_size: 3 };
        let v = relative_position(rect, Axis::X, Vec3::new(11.0, 64.0, 5.5), 0.6, 1.8);
        assert!((v.x - 0.5).abs() < 1e-6, "{v:?}");
        assert_eq!(v.y, 0.0);
        assert_eq!(v.z, 0.0);
    }
}
