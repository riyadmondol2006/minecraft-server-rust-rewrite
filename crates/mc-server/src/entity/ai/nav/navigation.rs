//! vanilla `PathNavigation` + `GroundPathNavigation` (stuck detection, path following, corner
//! cutting, surface targets, sun avoidance).
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use mc_protocol::types::{BlockPos, Vec3};

use super::walk;
use super::{MobInfo, Path, PathType};
use crate::entity::EntityBase;
use crate::entity::attributes::attr;
use crate::game::ctx::Ctx;
use crate::physics::{floor, vec};

/// Navigation kind (vanilla createNavigation subclasses).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavKind {
    Ground,
    /// WallClimberNavigation (spiders): ground + climbing toward an unreachable target
    WallClimber,
    /// AmphibiousPathNavigation (drowned in water): mcrs uses the ground evaluator
    Amphibious,
}

/// vanilla PathNavigation state.
#[derive(Clone, Debug)]
pub struct Navigation {
    pub kind: NavKind,
    pub path: Option<Path>,
    pub speed_modifier: f64,
    tick: i32,
    last_stuck_check: i32,
    timeout_timer: i64,
    last_timeout_check: i64,
    timeout_limit: f64,
    has_delayed_recomputation: bool,
    time_last_recompute: i64,
    target_pos: Option<BlockPos>,
    reach_range: i32,
    is_stuck: bool,
    last_stuck_check_pos: Vec3,
    timeout_cached_node: BlockPos,
    pub max_distance_to_waypoint: f32,
    max_visited_nodes_multiplier: f32,
    required_path_length: f32,
    max_visited_nodes: i32,
    pub avoid_sun: bool,
    pub can_path_to_targets_below_surface: bool,
    pub can_open_doors: bool,
    pub can_pass_doors: bool,
    pub can_float: bool,
    pub can_walk_over_fences: bool,
    /// WallClimberNavigation.pathToPosition
    pub climb_target: Option<BlockPos>,
    /// Whether the owning mob currently has a target (vanilla Mob.getMaxFallDistance input;
    /// kept in sync by `ai::set_target`).
    pub has_target: bool,
    /// vanilla getMaxFallDistance override (Creeper); `None` = the Mob rule.
    pub max_fall_rule: Option<fn(&EntityBase, &Ctx, bool) -> i32>,
    /// Identity of the current `path` object (vanilla compares Path references: brains keep
    /// the object in their PATH memory). Bumped whenever a different path object is installed.
    pub path_serial: u32,
    /// The path object replaced last (its final state), for PATH memories still naming it.
    pub prev_path: Option<(u32, Path)>,
}

/// vanilla Mob.getMaxFallDistance: `getComfortableFallDistance(0)` without a target, else the
/// health above a third of the maximum minus `(3 - difficulty) × 4`.
pub fn mob_max_fall_distance(e: &EntityBase, ctx: &Ctx, has_target: bool) -> i32 {
    if !has_target {
        return floor((0.0f32 + 3.0) as f64);
    }
    let (health, max) = (e.health(), e.living.as_deref().map(|l| l.max_health()).unwrap_or(0.0));
    let mut sacrifice = ((health - max * 0.33) as i32).wrapping_sub((3 - ctx.world.difficulty as i32) * 4);
    if sacrifice < 0 {
        sacrifice = 0;
    }
    floor((sacrifice as f32 + 3.0) as f64)
}

impl Navigation {
    /// vanilla constructor: maxVisitedNodes = floor(FOLLOW_RANGE base * 16)
    pub fn new(kind: NavKind, follow_range_base: f64) -> Navigation {
        Navigation {
            kind,
            path: None,
            speed_modifier: 0.0,
            tick: 0,
            last_stuck_check: 0,
            timeout_timer: 0,
            last_timeout_check: 0,
            timeout_limit: 0.0,
            has_delayed_recomputation: false,
            time_last_recompute: 0,
            target_pos: None,
            reach_range: 0,
            is_stuck: false,
            last_stuck_check_pos: Vec3::ZERO,
            timeout_cached_node: BlockPos::new(0, 0, 0),
            max_distance_to_waypoint: 0.5,
            max_visited_nodes_multiplier: 1.0,
            required_path_length: 16.0,
            max_visited_nodes: floor(follow_range_base * 16.0),
            avoid_sun: false,
            can_path_to_targets_below_surface: false,
            can_open_doors: false,
            can_pass_doors: true,
            can_float: false,
            can_walk_over_fences: false,
            climb_target: None,
            has_target: false,
            max_fall_rule: None,
            path_serial: 0,
            prev_path: None,
        }
    }
    /// Install a different path object (vanilla `this.path = …`).
    fn set_path(&mut self, p: Option<Path>) {
        if let Some(old) = self.path.take() {
            self.prev_path = Some((self.path_serial, old));
        }
        self.path_serial = self.path_serial.wrapping_add(1);
        self.path = p;
    }
    /// The path object a PATH memory names (`serial`), current or the last replaced one.
    pub fn path_by_serial(&self, serial: u32) -> Option<&Path> {
        if serial == self.path_serial {
            return self.path.as_ref();
        }
        match &self.prev_path {
            Some((s, p)) if *s == serial => Some(p),
            _ => None,
        }
    }
    /// vanilla createPath(Set<BlockPos>, reachRange) (no surface adjustment)
    pub fn create_path_to_any(
        &mut self,
        e: &EntityBase,
        ctx: &Ctx,
        malus: &super::Malus,
        targets: &[BlockPos],
        reach_range: i32,
    ) -> Option<Path> {
        let max = self.max_path_length(e);
        self.create_path_raw(e, ctx, malus, targets, reach_range, max)
    }
    pub fn is_done(&self) -> bool {
        self.path.as_ref().is_none_or(|p| p.is_done())
    }
    pub fn is_in_progress(&self) -> bool {
        !self.is_done()
    }
    pub fn is_stuck(&self) -> bool {
        self.is_stuck
    }
    pub fn stop(&mut self) {
        if self.path.is_some() {
            self.set_path(None);
        }
    }
    pub fn target_pos(&self) -> Option<BlockPos> {
        self.target_pos
    }
    fn max_path_length(&self, e: &EntityBase) -> f32 {
        let fr = e.living.as_deref().map(|l| l.attributes.value(attr::FOLLOW_RANGE)).unwrap_or(16.0) as f32;
        fr.max(self.required_path_length)
    }
    /// vanilla setRequiredPathLength
    pub fn set_required_path_length(&mut self, e: &EntityBase, len: f32) {
        self.required_path_length = len;
        self.max_visited_nodes = floor((self.max_path_length(e) * 16.0) as f64);
    }
    /// vanilla GroundPathNavigation.canUpdatePath
    fn can_update_path(&self, e: &EntityBase) -> bool {
        e.on_ground || crate::entity::living::travel::in_liquid(e) || e.vehicle.is_some()
    }
    /// vanilla GroundPathNavigation.getTempMobPos (surface y)
    fn temp_mob_pos(&self, e: &EntityBase, ctx: &Ctx) -> Vec3 {
        Vec3::new(e.pos.x, self.surface_y(e, ctx) as f64, e.pos.z)
    }
    fn surface_y(&self, e: &EntityBase, ctx: &Ctx) -> i32 {
        let in_floatable = e.in_water();
        if !in_floatable || !self.can_float {
            return floor(e.pos.y + 0.5);
        }
        let mut surface = floor(e.pos.y);
        let (bx, bz) = (floor(e.pos.x), floor(e.pos.z));
        let mut s = ctx.block_state(BlockPos::new(bx, surface, bz));
        let mut steps = 0;
        while walk::is_floatable(s) {
            surface += 1;
            s = ctx.block_state(BlockPos::new(bx, surface, bz));
            steps += 1;
            if steps > 16 {
                return floor(e.pos.y);
            }
        }
        surface
    }
    /// The pathfinding view of the mob.
    pub fn mob_info(&self, e: &EntityBase, ctx: &Ctx, malus: &super::Malus) -> MobInfo {
        let [w, h, _] = e.dims();
        let st = e.living.as_deref();
        let step = st.map(|l| l.attributes.value(attr::STEP_HEIGHT) as f32).unwrap_or(0.6);
        // vanilla getMaxFallDistance (Mob: health-based tolerance with a target)
        let max_fall = (self.max_fall_rule.unwrap_or(mob_max_fall_distance))(e, ctx, self.has_target);
        MobInfo {
            pos: e.pos,
            bb: e.bb(),
            width: w,
            height: h,
            on_ground: e.on_ground,
            max_up_step: step,
            max_fall_distance: max_fall,
            malus: malus.clone(),
            in_floatable_fluid: e.in_water(),
            can_open_doors: self.can_open_doors,
            can_pass_doors: self.can_pass_doors,
            can_float: self.can_float,
            can_walk_over_fences: self.can_walk_over_fences,
            min_y: ctx.level.dim.min_y,
            border: ctx.level.border_box(),
        }
    }
    /// vanilla createPath(Set<BlockPos>, radiusOffset, above, reachRange, maxPathLength)
    fn create_path_raw(
        &mut self,
        e: &EntityBase,
        ctx: &Ctx,
        malus: &super::Malus,
        targets: &[BlockPos],
        reach_range: i32,
        max_len: f32,
    ) -> Option<Path> {
        if targets.is_empty() || e.pos.y < ctx.level.dim.min_y as f64 || !self.can_update_path(e) {
            return None;
        }
        if let Some(p) = &self.path
            && !p.is_done()
            && self.target_pos.is_some_and(|t| targets.contains(&t))
        {
            return Some(p.clone());
        }
        let info = self.mob_info(e, ctx, malus);
        let path =
            super::find_path(&*ctx.level, &info, targets, max_len, reach_range, self.max_visited_nodes, self.max_visited_nodes_multiplier);
        if let Some(p) = &path {
            self.target_pos = Some(p.target);
            self.reach_range = reach_range;
            self.reset_stuck_timeout();
        }
        path
    }
    /// vanilla GroundPathNavigation.createPath(BlockPos, reachRange) (surface adjustment)
    pub fn create_path_to(&mut self, e: &EntityBase, ctx: &Ctx, malus: &super::Malus, pos: BlockPos, reach_range: i32) -> Option<Path> {
        if self.kind == NavKind::WallClimber {
            // WallClimberNavigation.createPath: remember the raw target
            self.climb_target = Some(pos);
        }
        if !ctx.is_loaded(pos) {
            return None;
        }
        let pos = if self.can_path_to_targets_below_surface { pos } else { find_surface_position(ctx, pos) };
        let max = self.max_path_length(e);
        self.create_path_raw(e, ctx, malus, &[pos], reach_range, max)
    }
    /// vanilla createPath(Entity target, reachRange) (Ground: the target's block position)
    pub fn create_path_to_entity(
        &mut self,
        e: &EntityBase,
        ctx: &Ctx,
        malus: &super::Malus,
        target: BlockPos,
        reach_range: i32,
    ) -> Option<Path> {
        self.create_path_to(e, ctx, malus, target, reach_range)
    }
    /// vanilla moveTo(x, y, z, speed)
    #[allow(clippy::too_many_arguments)] // vanilla's parameters + the split-out mob state
    pub fn move_to_pos(&mut self, e: &EntityBase, ctx: &Ctx, malus: &super::Malus, x: f64, y: f64, z: f64, reach: i32, speed: f64) -> bool {
        let p = self.create_path_to(e, ctx, malus, BlockPos::new(floor(x), floor(y), floor(z)), reach);
        self.move_to_path(e, ctx, p, speed)
    }
    /// vanilla moveTo(Path, speed)
    pub fn move_to_path(&mut self, e: &EntityBase, ctx: &Ctx, path: Option<Path>, speed: f64) -> bool {
        let Some(np) = path else {
            if self.path.is_some() {
                self.set_path(None);
            }
            return false;
        };
        if !np.same_as(self.path.as_ref()) {
            self.set_path(Some(np));
        }
        if self.is_done() {
            return false;
        }
        self.trim_path(e, ctx);
        if self.path.as_ref().is_none_or(|p| p.node_count() == 0) {
            return false;
        }
        self.speed_modifier = speed;
        let mp = self.temp_mob_pos(e, ctx);
        self.last_stuck_check = self.tick;
        self.last_stuck_check_pos = mp;
        true
    }
    /// vanilla recomputePath
    pub fn recompute_path(&mut self, e: &EntityBase, ctx: &Ctx, malus: &super::Malus) {
        if ctx.game_time() - self.time_last_recompute > 20 && self.can_update_path(e) {
            if let Some(t) = self.target_pos {
                if self.path.is_some() {
                    self.set_path(None);
                }
                let max = self.max_path_length(e);
                let rr = self.reach_range;
                let p = self.create_path_raw(e, ctx, malus, &[t], rr, max);
                self.set_path(p);
                self.time_last_recompute = ctx.game_time();
                self.has_delayed_recomputation = false;
            }
            return;
        }
        self.has_delayed_recomputation = true;
    }
    /// vanilla tick → returns the wanted position for the move control (x, y, z, speed).
    pub fn tick(&mut self, e: &EntityBase, ctx: &Ctx, malus: &super::Malus) -> Option<(f64, f64, f64, f64)> {
        if self.kind == NavKind::WallClimber && self.is_done() {
            // WallClimberNavigation.tick: head straight for pathToPosition once the path is done
            let p = self.climb_target?;
            let w = e.dims()[0] as f64;
            let closer = |b: BlockPos| {
                let (dx, dy, dz) = (b.x as f64 + 0.5 - e.pos.x, b.y as f64 + 0.5 - e.pos.y, b.z as f64 + 0.5 - e.pos.z);
                dx * dx + dy * dy + dz * dz < w * w
            };
            if closer(p) || (e.pos.y > p.y as f64 && closer(BlockPos::new(p.x, floor(e.pos.y), p.z))) {
                self.climb_target = None;
                return None;
            }
            return Some((p.x as f64, p.y as f64, p.z as f64, self.speed_modifier));
        }
        self.tick += 1;
        if self.has_delayed_recomputation {
            self.recompute_path(e, ctx, malus);
        }
        if self.is_done() {
            return None;
        }
        let width = e.dims()[0];
        if self.can_update_path(e) {
            self.follow_the_path(e, ctx);
        } else if self.path.as_ref().is_some_and(|p| !p.is_done()) {
            let mp = self.temp_mob_pos(e, ctx);
            let p = self.path.as_mut()?;
            let pos = p.next_entity_pos(width);
            if mp.y > pos.y && !e.on_ground && floor(mp.x) == floor(pos.x) && floor(mp.z) == floor(pos.z) {
                p.advance();
            }
        }
        if self.is_done() {
            return None;
        }
        let target = self.path.as_ref().expect("not done").next_entity_pos(width);
        let gy = ground_y(ctx, target);
        Some((target.x, gy, target.z, self.speed_modifier))
    }
    /// vanilla followThePath
    fn follow_the_path(&mut self, e: &EntityBase, ctx: &Ctx) {
        let mob_pos = self.temp_mob_pos(e, ctx);
        let w = e.dims()[0];
        self.max_distance_to_waypoint = if w > 0.75 { w / 2.0 } else { 0.75 - w / 2.0 };
        let Some(p) = self.path.as_ref() else { return };
        let cur = p.next_node_pos();
        let xd = (e.pos.x - (cur.x as f64 + 0.5)).abs();
        let yd = (e.pos.y - cur.y as f64).abs();
        let zd = (e.pos.z - (cur.z as f64 + 0.5)).abs();
        let close = xd < self.max_distance_to_waypoint as f64 && zd < self.max_distance_to_waypoint as f64 && yd < 1.0;
        let cut = can_cut_corner(p.next_node().ty) && self.should_target_next_node_in_direction(e, mob_pos);
        if (close || cut)
            && let Some(p) = self.path.as_mut()
        {
            p.advance();
        }
        self.do_stuck_detection(e, ctx, mob_pos);
    }
    fn should_target_next_node_in_direction(&self, e: &EntityBase, mob_pos: Vec3) -> bool {
        let Some(p) = self.path.as_ref() else { return false };
        if p.next + 1 >= p.node_count() {
            return false;
        }
        let cn = p.next_node_pos();
        let current = Vec3::new(cn.x as f64 + 0.5, cn.y as f64, cn.z as f64 + 0.5);
        if vec::distance_to_sqr(mob_pos, current) >= 4.0 {
            return false;
        }
        // vanilla canMoveDirectly: false for ground navigation
        let nn = p.node_pos(p.next + 1);
        let next = Vec3::new(nn.x as f64 + 0.5, nn.y as f64, nn.z as f64 + 0.5);
        let to_cur = vec::sub(current, mob_pos);
        let to_next = vec::sub(next, mob_pos);
        let cur_sqr = vec::length_sqr(to_cur);
        let next_sqr = vec::length_sqr(to_next);
        let closer_to_next = next_sqr < cur_sqr;
        let within_current = cur_sqr < 0.5;
        if closer_to_next || within_current {
            let md = vec::normalize(to_cur);
            let pd = vec::normalize(to_next);
            return pd.x * md.x + pd.y * md.y + pd.z * md.z < 0.0;
        }
        let _ = e;
        false
    }
    /// vanilla doStuckDetection
    fn do_stuck_detection(&mut self, e: &EntityBase, ctx: &Ctx, mob_pos: Vec3) {
        let speed = e.living.as_deref().map(|l| l.speed).unwrap_or(0.0);
        if self.tick - self.last_stuck_check > 100 {
            let eff = if speed >= 1.0 { speed } else { speed * speed };
            let thr = eff * 100.0 * 0.25;
            if vec::distance_to_sqr(mob_pos, self.last_stuck_check_pos) < (thr * thr) as f64 {
                self.is_stuck = true;
                self.stop();
            } else {
                self.is_stuck = false;
            }
            self.last_stuck_check = self.tick;
            self.last_stuck_check_pos = mob_pos;
        }
        if let Some(p) = self.path.as_ref()
            && !p.is_done()
        {
            let pos = p.next_node_pos();
            let time = ctx.game_time();
            if pos == self.timeout_cached_node {
                self.timeout_timer += time - self.last_timeout_check;
            } else {
                self.timeout_cached_node = pos;
                let c = Vec3::new(pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5);
                let d = vec::distance_to_sqr(mob_pos, c).sqrt();
                self.timeout_limit = if speed > 0.0 { d / speed as f64 * 20.0 } else { 0.0 };
            }
            if self.timeout_limit > 0.0 && self.timeout_timer as f64 > self.timeout_limit * 3.0 {
                self.reset_stuck_timeout();
                self.stop();
            }
            self.last_timeout_check = time;
        }
    }
    fn reset_stuck_timeout(&mut self) {
        self.timeout_cached_node = BlockPos::new(0, 0, 0);
        self.timeout_timer = 0;
        self.timeout_limit = 0.0;
        self.is_stuck = false;
    }
    /// vanilla trimPath (cauldrons) + GroundPathNavigation (sun avoidance)
    fn trim_path(&mut self, e: &EntityBase, ctx: &Ctx) {
        let Some(p) = self.path.as_mut() else { return };
        for i in 0..p.node_count() {
            let n = p.nodes[i].clone();
            let s = ctx.block_state(n.pos());
            if crate::block::tags::state_has(s, "minecraft:cauldrons") {
                let mut moved = n.clone();
                moved.y += 1;
                p.nodes[i] = moved;
                if i + 1 < p.node_count() && n.y >= p.nodes[i + 1].y {
                    let mut nn = n.clone();
                    nn.x = p.nodes[i + 1].x;
                    nn.z = p.nodes[i + 1].z;
                    nn.y = n.y + 1;
                    p.nodes[i + 1] = nn;
                }
            }
        }
        if !self.avoid_sun || ctx.can_see_sky(BlockPos::new(floor(e.pos.x), floor(e.pos.y + 0.5), floor(e.pos.z))) {
            return;
        }
        let Some(p) = self.path.as_mut() else { return };
        for i in 0..p.node_count() {
            if ctx.can_see_sky(p.nodes[i].pos()) {
                p.nodes.truncate(i);
                return;
            }
        }
    }
    /// vanilla shouldRecomputePath(pos)
    pub fn should_recompute_path(&self, e: &EntityBase, pos: BlockPos) -> bool {
        if self.has_delayed_recomputation {
            return false;
        }
        let Some(p) = self.path.as_ref() else { return false };
        if p.is_done() || p.node_count() == 0 {
            return false;
        }
        let t = p.end_node().expect("non-empty");
        let mid = Vec3::new((t.x as f64 + e.pos.x) / 2.0, (t.y as f64 + e.pos.y) / 2.0, (t.z as f64 + e.pos.z) / 2.0);
        let c = Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5);
        let r = (p.node_count() - p.next) as f64;
        vec::distance_to_sqr(c, mid) < r * r
    }
    /// vanilla isStableDestination
    pub fn is_stable_destination(ctx: &Ctx, pos: BlockPos) -> bool {
        ctx.block_state(BlockPos::new(pos.x, pos.y - 1, pos.z)).physical().solid_render
    }
}

/// vanilla canCutCorner
pub fn can_cut_corner(t: PathType) -> bool {
    !matches!(t, PathType::FireInNeighbor | PathType::DamagingInNeighbor | PathType::WalkableDoor)
}

/// vanilla getGroundY
fn ground_y(ctx: &Ctx, target: Vec3) -> f64 {
    let bp = BlockPos::new(floor(target.x), floor(target.y), floor(target.z));
    if ctx.block_state(BlockPos::new(bp.x, bp.y - 1, bp.z)).is_air() { target.y } else { walk::floor_level(&*ctx.level, bp) }
}

/// vanilla GroundPathNavigation.findSurfacePosition
fn find_surface_position(ctx: &Ctx, mut pos: BlockPos) -> BlockPos {
    let min_y = ctx.level.dim.min_y;
    let max_y = ctx.level.max_y();
    let at = |p: BlockPos| ctx.block_state(p);
    if at(pos).is_air() {
        let mut y = pos.y - 1;
        while y >= min_y && at(BlockPos::new(pos.x, y, pos.z)).is_air() {
            y -= 1;
        }
        if y >= min_y {
            return BlockPos::new(pos.x, y + 1, pos.z);
        }
        let mut y = pos.y + 1;
        while y <= max_y && at(BlockPos::new(pos.x, y, pos.z)).is_air() {
            y += 1;
        }
        pos = BlockPos::new(pos.x, y, pos.z);
    }
    if at(pos).physical().solid {
        let mut y = pos.y + 1;
        while y <= max_y && at(BlockPos::new(pos.x, y, pos.z)).physical().solid {
            y += 1;
        }
        return BlockPos::new(pos.x, y, pos.z);
    }
    pos
}
