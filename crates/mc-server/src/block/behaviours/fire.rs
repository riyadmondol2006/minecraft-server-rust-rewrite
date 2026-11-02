//! vanilla `BaseFireBlock`, `FireBlock` (spread, burn-out, ageing, rain) and `SoulFireBlock`.
//!
//! OWNERSHIP: agent B. Flammability (`igniteOdds` / `burnOdds`) is the jar's `FireBlock`
//! table (`block/vanilla.rs`). Nether portal lighting from fire (`PortalShape`) is not
//! implemented yet (logged); entity ignition (`entityInside`) is agent A's.

use mc_data::BlockState;
use mc_protocol::types::{BlockPos, Direction};

use crate::block::PosExt;
use crate::block::ids as B;
use crate::block::props;
use crate::block::shapes::is_face_sturdy;
use crate::block::tags::keys;
use crate::block::{BlockBehaviour, PlaceContext};
use crate::game::ctx::Ctx;

/// vanilla `LevelEvent.SOUND_EXTINGUISH_FIRE`
pub const LEVEL_EVENT_EXTINGUISH_FIRE: i32 = 1009;

/// vanilla `FireBlock.getIgniteOdds(BlockState)` (0 for waterlogged states)
pub fn ignite_odds(s: BlockState) -> i32 {
    if props::WATERLOGGED.bool(s) {
        return 0;
    }
    crate::block::vanilla::FIRE_ODDS.get(s.block().0 as usize).map_or(0, |o| o.0 as i32)
}

/// vanilla `FireBlock.getBurnOdds(BlockState)` (0 for waterlogged states)
pub fn burn_odds(s: BlockState) -> i32 {
    if props::WATERLOGGED.bool(s) {
        return 0;
    }
    crate::block::vanilla::FIRE_ODDS.get(s.block().0 as usize).map_or(0, |o| o.1 as i32)
}

/// vanilla `FireBlock.canBurn`
pub fn can_burn(s: BlockState) -> bool {
    ignite_odds(s) > 0
}

/// vanilla `SoulFireBlock.canSurviveOnBlock`
pub fn soul_fire_can_survive_on(s: BlockState) -> bool {
    keys::SOUL_FIRE_BASE_BLOCKS.state(s)
}

/// vanilla `BaseFireBlock.getState(level, pos)`: soul fire on soul fire base blocks, else
/// `FireBlock.getStateForPlacement`.
pub fn base_fire_state(ctx: &Ctx, pos: BlockPos) -> BlockState {
    if soul_fire_can_survive_on(ctx.block_state(pos.below())) {
        return B::SOUL_FIRE.default_state();
    }
    fire_state_for_placement(ctx, pos)
}

/// vanilla `BaseFireBlock.canBePlacedAt(level, pos, forwardDirection)` (flint and steel, fire
/// charges, dispensers).
pub fn can_be_placed_at(ctx: &mut Ctx, pos: BlockPos, forward: Direction) -> bool {
    if !ctx.block_state(pos).is_air() {
        return false;
    }
    let fire = base_fire_state(ctx, pos);
    crate::block::behaviour(fire.block()).can_survive(fire, ctx, pos) || is_portal(ctx, pos, forward)
}

/// vanilla `BaseFireBlock.isPortal`
fn is_portal(ctx: &mut Ctx, pos: BlockPos, forward: Direction) -> bool {
    use crate::block::shapes::DirExt;
    use crate::physics::Axis;
    let dim = ctx.level.dim.name.as_str();
    if dim != "minecraft:overworld" && dim != "minecraft:the_nether" {
        return false;
    }
    for face in Direction::ALL {
        // PortalShape.FRAME: obsidian
        if ctx.block_state(pos.relative(face)).block() == B::OBSIDIAN {
            let axis = if forward.is_horizontal() {
                forward.counter_clock_wise().axis()
            } else if ctx.level.random.next_int_bound(2) == 0 {
                // Direction.Plane.HORIZONTAL.getRandomAxis: {X, Z}[nextInt(2)]
                Axis::X
            } else {
                Axis::Z
            };
            return crate::block::behaviours::portal::PortalShape::find_empty(ctx, pos, axis).is_some();
        }
    }
    false
}

/// vanilla `FireBlock.getStateForPlacement(level, pos)`
pub fn fire_state_for_placement(ctx: &Ctx, pos: BlockPos) -> BlockState {
    let below = pos.below();
    let below_state = ctx.block_state(below);
    let fire = B::FIRE.default_state();
    if can_burn(below_state) || is_face_sturdy(below_state, below, Direction::Up) {
        return fire;
    }
    let mut r = fire;
    // Direction.values() minus DOWN
    for (d, p) in [
        (Direction::Up, &props::UP),
        (Direction::North, &props::NORTH),
        (Direction::South, &props::SOUTH),
        (Direction::West, &props::WEST),
        (Direction::East, &props::EAST),
    ] {
        r = p.with_bool(r, can_burn(ctx.block_state(pos.relative(d))));
    }
    r
}

/// vanilla `FireBlock.isValidFireLocation`
fn is_valid_fire_location(ctx: &Ctx, pos: BlockPos) -> bool {
    Direction::ALL.into_iter().any(|d| can_burn(ctx.block_state(pos.relative(d))))
}

/// vanilla `FireBlock.getStateWithAge`
fn state_with_age(ctx: &Ctx, pos: BlockPos, age: i32) -> BlockState {
    let s = base_fire_state(ctx, pos);
    if s.block() == B::FIRE { props::AGE.with_int(s, age) } else { s }
}

/// vanilla `FireBlock.getIgniteOdds(level, pos)` (empty blocks next to flammable ones)
fn ignite_odds_at(ctx: &Ctx, pos: BlockPos) -> i32 {
    if !ctx.block_state(pos).is_air() {
        return 0;
    }
    Direction::ALL.into_iter().map(|d| ignite_odds(ctx.block_state(pos.relative(d)))).max().unwrap_or(0)
}

/// vanilla `FireBlock.getFireTickDelay` (30 + nextInt(10), level random)
fn fire_tick_delay(ctx: &mut Ctx) -> i32 {
    30 + ctx.level.random.next_int_bound(10)
}

/// vanilla `FireBlock.isNearRain`
fn is_near_rain(ctx: &Ctx, pos: BlockPos) -> bool {
    ctx.is_raining_at(pos)
        || ctx.is_raining_at(pos.west())
        || ctx.is_raining_at(pos.east())
        || ctx.is_raining_at(pos.north())
        || ctx.is_raining_at(pos.south())
}

/// The dimension's `infiniburn` block tag (`DimensionType.infiniburn`).
fn is_infiniburn(ctx: &Ctx, s: BlockState) -> bool {
    match ctx.level.dim.name.as_str() {
        "minecraft:the_nether" => keys::INFINIBURN_NETHER.state(s),
        "minecraft:the_end" => keys::INFINIBURN_END.state(s),
        "minecraft:overworld" | "minecraft:overworld_caves" => keys::INFINIBURN_OVERWORLD.state(s),
        other => {
            let tag = ctx
                .data()
                .registries
                .get_json("minecraft:dimension_type", other)
                .and_then(|j| j.get("infiniburn"))
                .and_then(|v| v.as_str())
                .map(|t| t.trim_start_matches('#').to_owned());
            tag.is_some_and(|t| crate::block::tags::state_has(s, &t))
        }
    }
}

/// vanilla `EnvironmentAttributes.INCREASED_FIRE_BURNOUT` at `pos`: the noise biome's attribute
/// (override) over the dimension value (default false).
pub fn increased_fire_burnout(ctx: &Ctx, pos: BlockPos) -> bool {
    positional_bool_attribute(ctx, "minecraft:gameplay/increased_fire_burnout", pos)
}

/// A boolean positional environment attribute: biome layer (`getNoiseBiomeAtPosition`, plain
/// override values) over the dimension type's constant layer. Timeline / weather layers do not
/// carry boolean gameplay attributes in vanilla data.
pub fn positional_bool_attribute(ctx: &Ctx, attr: &'static str, pos: BlockPos) -> bool {
    let base = crate::fluid::dim_attribute_bool(ctx, attr);
    let Some(c) = ctx.level.chunks.get(&mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4)) else { return base };
    let biome = c.data.chunk.get_biome(((pos.x >> 2) & 3) as u32, pos.y >> 2, ((pos.z >> 2) & 3) as u32);
    let Some(name) = ctx.level.biomes.get(biome as usize) else { return base };
    thread_local! {
        static CACHE: std::cell::RefCell<std::collections::HashMap<(String, &'static str), Option<bool>>> = Default::default();
    }
    let key = (name.clone(), attr);
    let v = CACHE.with(|c| c.borrow().get(&key).copied());
    let v = match v {
        Some(v) => v,
        None => {
            let v = ctx
                .data()
                .registries
                .get_json("minecraft:worldgen/biome", name)
                .and_then(|j| j.get("attributes"))
                .and_then(|a| a.get(attr))
                .and_then(|v| v.as_bool());
            CACHE.with(|c| c.borrow_mut().insert(key, v));
            v
        }
    };
    v.unwrap_or(base)
}

/// vanilla `BaseFireBlock` + `FireBlock`
pub struct Fire;
pub static FIRE: Fire = Fire;

/// vanilla `SoulFireBlock`
pub struct SoulFire;
pub static SOUL_FIRE: SoulFire = SoulFire;

/// vanilla `BaseFireBlock.onPlace` (portal creation first; then survival)
fn base_on_place(ctx: &mut Ctx, state: BlockState, pos: BlockPos, old: BlockState) -> bool {
    if old.block() == state.block() {
        return false;
    }
    let dim = ctx.level.name.as_str();
    if (dim == "minecraft:overworld" || dim == "minecraft:the_nether") && crate::block::behaviours::portal::try_create_portal(ctx, pos) {
        return false;
    }
    if !crate::block::behaviour(state.block()).can_survive(state, ctx, pos) {
        ctx.remove_block(pos, false);
    }
    true
}

impl BlockBehaviour for Fire {
    fn class_name(&self) -> &'static str {
        "FireBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, _block: mc_data::Block) -> Option<BlockState> {
        Some(base_fire_state(ctx, place.clicked_pos()))
    }
    fn can_survive(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        let below = pos.below();
        is_face_sturdy(ctx.block_state(below), below, Direction::Up) || is_valid_fire_location(ctx, pos)
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _dir: Direction, _np: BlockPos, _ns: BlockState) -> BlockState {
        if self.can_survive(state, ctx, pos) { state_with_age(ctx, pos, props::AGE.int(state)) } else { BlockState::AIR }
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, old: BlockState, _moved: bool) {
        base_on_place(ctx, state, pos, old);
        // vanilla FireBlock.onPlace: super.onPlace, then always schedule
        let d = fire_tick_delay(ctx);
        ctx.schedule_tick(pos, B::FIRE, d);
    }
    fn tick(&self, mut state: BlockState, ctx: &mut Ctx, pos: BlockPos) {
        let d = fire_tick_delay(ctx);
        ctx.schedule_tick(pos, B::FIRE, d);
        if !ctx.can_spread_fire_around(pos) {
            return;
        }
        if !self.can_survive(state, ctx, pos) {
            ctx.remove_block(pos, false);
        }
        let below_state = ctx.block_state(pos.below());
        let infiniburn = is_infiniburn(ctx, below_state);
        let age = props::AGE.int(state);
        if !infiniburn && ctx.level.is_raining() && is_near_rain(ctx, pos) && ctx.level.random.next_float() < 0.2 + age as f32 * 0.03 {
            ctx.remove_block(pos, false);
            return;
        }
        let new_age = 15.min(age + ctx.level.random.next_int_bound(3) / 2);
        if age != new_age {
            state = props::AGE.with_int(state, new_age);
            ctx.set_block(pos, state, crate::block::flags::UPDATE_NONE);
        }
        if !infiniburn {
            if !is_valid_fire_location(ctx, pos) {
                let below = pos.below();
                if !is_face_sturdy(ctx.block_state(below), below, Direction::Up) || age > 3 {
                    ctx.remove_block(pos, false);
                }
                return;
            }
            if age == 15 && ctx.level.random.next_int_bound(4) == 0 && !can_burn(ctx.block_state(pos.below())) {
                ctx.remove_block(pos, false);
                return;
            }
        }
        let increased = increased_fire_burnout(ctx, pos);
        let extra = if increased { -50 } else { 0 };
        check_burn_out(ctx, pos.east(), 300 + extra, age);
        check_burn_out(ctx, pos.west(), 300 + extra, age);
        check_burn_out(ctx, pos.below(), 250 + extra, age);
        check_burn_out(ctx, pos.above(), 250 + extra, age);
        check_burn_out(ctx, pos.north(), 300 + extra, age);
        check_burn_out(ctx, pos.south(), 300 + extra, age);
        let difficulty = ctx.world.difficulty as i32;
        for xx in -1..=1 {
            for zz in -1..=1 {
                for yy in -1..=4 {
                    if xx == 0 && yy == 0 && zz == 0 {
                        continue;
                    }
                    let rate = if yy > 1 { 100 + (yy - 1) * 100 } else { 100 };
                    let test = BlockPos::new(pos.x + xx, pos.y + yy, pos.z + zz);
                    let odds_here = ignite_odds_at(ctx, test);
                    if odds_here <= 0 {
                        continue;
                    }
                    let mut odds = (odds_here + 40 + difficulty * 7) / (age + 30);
                    if increased {
                        odds /= 2;
                    }
                    if odds > 0 && ctx.level.random.next_int_bound(rate) <= odds && (!ctx.level.is_raining() || !is_near_rain(ctx, test)) {
                        let spread_age = 15.min(age + ctx.level.random.next_int_bound(5) / 4);
                        let s = state_with_age(ctx, test, spread_age);
                        ctx.set_block_and_update(test, s);
                    }
                }
            }
        }
    }
    fn player_will_destroy(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState, player: usize) -> BlockState {
        ctx.level_event(None, LEVEL_EVENT_EXTINGUISH_FIRE, pos, 0);
        crate::block::player_will_destroy_default(ctx, pos, state, player)
    }
    fn drops(&self, _s: BlockState, _ctx: &mut Ctx, _p: BlockPos, _t: &crate::item::ItemStack) -> Vec<crate::item::ItemStack> {
        Vec::new()
    }
}

/// vanilla `FireBlock.checkBurnOut`
fn check_burn_out(ctx: &mut Ctx, pos: BlockPos, chance: i32, age: i32) {
    let odds = burn_odds(ctx.block_state(pos));
    if ctx.level.random.next_int_bound(chance) < odds {
        let old = ctx.block_state(pos);
        if ctx.level.random.next_int_bound(age + 10) < 5 && !ctx.is_raining_at(pos) {
            let new_age = (age + ctx.level.random.next_int_bound(5) / 4).min(15);
            let s = state_with_age(ctx, pos, new_age);
            ctx.set_block_and_update(pos, s);
        } else {
            ctx.remove_block(pos, false);
        }
        if crate::block::registry::is_instance(old.block(), "TntBlock") {
            crate::redstone::tnt::prime(ctx, pos, None);
        }
    }
}

impl BlockBehaviour for SoulFire {
    fn class_name(&self) -> &'static str {
        "SoulFireBlock"
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, _block: mc_data::Block) -> Option<BlockState> {
        Some(base_fire_state(ctx, place.clicked_pos()))
    }
    fn can_survive(&self, _state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        soul_fire_can_survive_on(ctx.block_state(pos.below()))
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, _dir: Direction, _np: BlockPos, _ns: BlockState) -> BlockState {
        if self.can_survive(state, ctx, pos) { B::SOUL_FIRE.default_state() } else { BlockState::AIR }
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, old: BlockState, _moved: bool) {
        base_on_place(ctx, state, pos, old);
    }
    fn player_will_destroy(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState, player: usize) -> BlockState {
        ctx.level_event(None, LEVEL_EVENT_EXTINGUISH_FIRE, pos, 0);
        crate::block::player_will_destroy_default(ctx, pos, state, player)
    }
    fn drops(&self, _s: BlockState, _ctx: &mut Ctx, _p: BlockPos, _t: &crate::item::ItemStack) -> Vec<crate::item::ItemStack> {
        Vec::new()
    }
}

impl Ctx<'_> {
    /// vanilla `ServerLevel.canSpreadFireAround(pos)`: `fire_spread_radius_around_player` = -1,
    /// or a non-spectator player in this level within that distance of the block corner.
    pub fn can_spread_fire_around(&self, pos: BlockPos) -> bool {
        let radius = self.rule_int("minecraft:fire_spread_radius_around_player");
        if radius == -1 {
            return true;
        }
        let (x, y, z) = (pos.x as f64, pos.y as f64, pos.z as f64);
        self.players.iter().any(|p| {
            if p.level != self.li || p.removed || p.is_spectator() {
                return false;
            }
            let (dx, dy, dz) = (p.pos.x - x, p.pos.y - y, p.pos.z - z);
            (dx * dx + dy * dy + dz * dz).sqrt() < radius as f64
        })
    }
}

/// vanilla `BaseFireBlock.fireDamage` (`FireBlock` 1.0, `SoulFireBlock` 2.0); `None` for other
/// blocks. Its `entityInside` (CLEAR_FREEZE, FIRE_IGNITE, then `inFire` damage) is applied by
/// the inside-block passes of entities and players.
pub fn fire_damage(s: BlockState) -> Option<f32> {
    match s.block().name() {
        "minecraft:fire" => Some(1.0),
        "minecraft:soul_fire" => Some(2.0),
        _ => None,
    }
}

/// vanilla `BaseFireBlock.fireIgnite` on an entity's remaining fire ticks (`player` adds the
/// `ServerPlayer` 1..2 random ticks); returns the new value.
pub fn fire_ignite(remaining: i32, fire_immune: bool, player: bool, ctx: &mut Ctx) -> i32 {
    if fire_immune {
        return remaining;
    }
    let mut r = remaining;
    if r < 0 {
        r += 1;
    } else if player {
        r += 1 + ctx.level.random.next_int_bound(2);
    }
    // igniteForSeconds(8) → igniteForTicks(160)
    if (0..160).contains(&r) {
        r = 160;
    }
    r
}

#[cfg(test)]
mod tests {
    use crate::block::testkit::TestWorld;
    use mc_protocol::types::Vec3;

    /// A survival player standing in fire ignites after the 20 fire-immune ticks and takes
    /// `inFire` damage; an item dropped into fire burns up.
    #[test]
    fn fire_burns_players_and_items() {
        let Some(mut w) = TestWorld::flat(1) else { return };
        let y = -60;
        let p = w.add_player("Burner", (0.5, y as f64, 0.5), "survival");
        w.run(&format!("setblock 0 {y} 0 minecraft:fire"));
        w.run(&format!("summon minecraft:item 4.5 {y} 4.5 {{Item:{{id:\"minecraft:oak_log\",count:1}},PickupDelay:32767s}}"));
        w.run(&format!("setblock 4 {y} 4 minecraft:fire"));
        for _ in 0..30 {
            w.g.players[p].pos = Vec3::new(0.5, y as f64, 0.5);
            w.tick();
            let mut ctx = w.g.ctx(w.g.players[p].level);
            crate::game::tick::player_do_tick(&mut ctx, p);
        }
        let pl = &w.g.players[p];
        assert!(pl.combat.remaining_fire_ticks > 0, "player ignited: {}", pl.combat.remaining_fire_ticks);
        assert!(pl.health < 20.0, "player hurt by fire: {}", pl.health);
        let item_kind = crate::entity::types::kind("minecraft:item");
        let area = crate::physics::Aabb::new(3.0, (y - 1) as f64, 3.0, 6.0, (y + 2) as f64, 6.0);
        let mut items = 0;
        w.g.levels[0].entities.query(&area, |_, e| {
            if e.base.kind == item_kind && e.base.removed.is_none() {
                items += 1;
            }
            true
        });
        assert_eq!(items, 0, "the log burned in the fire");
    }
}
