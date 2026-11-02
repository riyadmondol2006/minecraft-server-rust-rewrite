//! The crafter's redstone crafting: vanilla `CrafterBlock` (`neighborChanged` rising edge → 4-tick
//! scheduled tick → `dispenseFrom`), `CrafterBlock.dispenseItem` (into the container in front
//! through `HopperBlockEntity.addItem`, one item at a time into crafters / small containers,
//! otherwise dropped with `DefaultDispenseItemBehavior.spawnItem`), the
//! `crafter_recipe_crafted` trigger for players within 8.5 blocks, and the crafting-state
//! countdown of `CrafterBlockEntity.serverTick` (in `menu::crafter`).
//!
//! `RecipeCache` is a pure lookup cache in vanilla; mcrs looks the recipe up every time.
//!
//! OWNERSHIP: gameplay (blocks).

use mc_data::BlockState;
use mc_protocol::types::{BlockPos, Direction, Vec3};

use crate::block::PosExt as _;
use crate::block::props;
use crate::block_entity::hopper::{From, Io, add_item, container_at};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;
use crate::menu::crafter::CrafterBlockEntity;

/// vanilla `CrafterBlock.CRAFTING_TICK_DELAY`
const CRAFTING_TICK_DELAY: i32 = 4;
/// vanilla `CrafterBlock.MAX_CRAFTING_TICKS`
const MAX_CRAFTING_TICKS: i32 = 6;

/// `FrontAndTop.front()` of the `orientation` property (`north_up`, `down_east`, ...)
pub fn front(state: BlockState) -> Direction {
    let name = props::ORIENTATION.str(state).unwrap_or("north_up");
    let first = name.split('_').next().unwrap_or("north");
    Direction::ALL.iter().copied().find(|d| d.name() == first).unwrap_or(Direction::North)
}

/// `Direction.get3DDataValue`
fn dir_id(d: Direction) -> i32 {
    Direction::ALL.iter().position(|x| *x == d).unwrap_or(0) as i32
}

fn set_be_triggered(ctx: &mut Ctx, pos: BlockPos, triggered: bool) {
    if let Some(c) = ctx.level.block_entity_mut(pos).and_then(|b| b.logic_as_mut::<CrafterBlockEntity>()) {
        c.triggered = triggered;
    }
}

/// vanilla `CrafterBlock.neighborChanged`
pub fn neighbor_changed(ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
    let should_trigger = ctx.has_neighbor_signal(pos);
    let is_triggered = props::TRIGGERED.bool(state);
    if should_trigger && !is_triggered {
        ctx.schedule_tick(pos, state.block(), CRAFTING_TICK_DELAY);
        ctx.set_block(pos, props::TRIGGERED.with_bool(state, true), crate::block::flags::UPDATE_CLIENTS);
        set_be_triggered(ctx, pos, true);
    } else if !should_trigger && is_triggered {
        let s = props::CRAFTING.with_bool(props::TRIGGERED.with_bool(state, false), false);
        ctx.set_block(pos, s, crate::block::flags::UPDATE_CLIENTS);
        set_be_triggered(ctx, pos, false);
    }
}

/// vanilla `CrafterBlock.setPlacedBy`
pub fn set_placed_by(ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
    if props::TRIGGERED.bool(state) {
        ctx.schedule_tick(pos, state.block(), CRAFTING_TICK_DELAY);
    }
}

/// vanilla `CrafterBlock.dispenseFrom`
pub fn dispense_from(ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
    let Some(items) = ctx.level.block_entity(pos).and_then(|b| b.logic_as::<CrafterBlockEntity>()).map(|c| c.items.clone()) else { return };
    if items.len() != 9 {
        return;
    }
    let input = crate::recipe::CraftingInput::of_positioned(3, 3, &items).input;
    let res = crate::item::resources::get();
    // RecipeCache.get: an empty input has no recipe
    let recipe = if input.is_empty() { None } else { res.recipes.crafting_recipe_for(&input, None) };
    let Some(recipe) = recipe else {
        ctx.level_event(None, 1050, pos, 0);
        return;
    };
    let mut results = crate::recipe::crafting_assemble(recipe, &input, &res);
    if results.is_empty() {
        ctx.level_event(None, 1050, pos, 0);
        return;
    }
    if let Some(c) = ctx.level.block_entity_mut(pos).and_then(|b| b.logic_as_mut::<CrafterBlockEntity>()) {
        c.crafting_ticks_remaining = MAX_CRAFTING_TICKS;
    }
    ctx.set_block(pos, props::CRAFTING.with_bool(state, true), crate::block::flags::UPDATE_CLIENTS);
    // ItemStack.onCraftedBySystem → Item.onCraftedPostProcess
    crate::item::maps::on_crafted_post_process(ctx, &mut results);
    let recipe_id = recipe.id.clone();
    let remaining = crate::recipe::crafting_remaining(recipe, &input);
    dispense_item(ctx, pos, state, results, &recipe_id);
    for r in remaining {
        if !r.is_empty() {
            dispense_item(ctx, pos, state, r, &recipe_id);
        }
    }
    // every non-empty slot loses one item
    if let Some(c) = ctx.level.block_entity_mut(pos).and_then(|b| b.logic_as_mut::<CrafterBlockEntity>()) {
        for it in c.items.iter_mut() {
            if !it.is_empty() {
                it.shrink(1);
            }
        }
    }
    // BlockEntity.setChanged: chunk dirty + comparator update
    ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
    let now = ctx.block_state(pos);
    ctx.update_neighbour_for_output_signal(pos, now.block());
}

/// `Container.getMaxStackSize(stack)` of the container in front (`min(container, item)`).
fn max_stack_size_for(io: &Io, c: crate::block_entity::hopper::Loc, stack: &ItemStack) -> i32 {
    io.max_stack_size(c).min(stack.max_stack_size())
}

/// vanilla `CrafterBlock.dispenseItem`
fn dispense_item(ctx: &mut Ctx, pos: BlockPos, state: BlockState, results: ItemStack, recipe: &str) {
    let dir = front(state);
    let target = pos.relative_n(dir, 1);
    let into = container_at(ctx, target);
    let mut remaining = results.clone();
    if let Some(c) = into {
        let mut io = Io { ctx: &mut *ctx, me: None };
        let into_is_crafter = io.is_crafter(c);
        if into_is_crafter || results.count > max_stack_size_for(&io, c, &results) {
            while !remaining.is_empty() {
                let copy = remaining.copy_with_count(1);
                let left = add_item(&mut io, From::Other, c, copy, Some(dir.opposite()));
                if !left.is_empty() {
                    break;
                }
                remaining.shrink(1);
            }
        } else {
            while !remaining.is_empty() {
                let old = remaining.count;
                remaining = add_item(&mut io, From::Other, c, remaining, Some(dir.opposite()));
                if old == remaining.count {
                    break;
                }
            }
        }
    }
    if !remaining.is_empty() {
        let center = Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5);
        let (sx, sy, sz) = dir.offset();
        let at = Vec3::new(center.x + 0.7 * sx as f64, center.y + 0.7 * sy as f64, center.z + 0.7 * sz as f64);
        crate::block::dispenser::spawn_item(ctx, remaining, 6, dir, at);
        // AABB.ofSize(center, 17, 17, 17); getEntitiesOfClass skips spectators
        let area =
            crate::physics::Aabb::new(center.x - 8.5, center.y - 8.5, center.z - 8.5, center.x + 8.5, center.y + 8.5, center.z + 8.5);
        let items =
            ctx.level.block_entity(pos).and_then(|b| b.logic_as::<CrafterBlockEntity>()).map(|c| c.items.clone()).unwrap_or_default();
        let near: Vec<usize> =
            ctx.level_players().filter(|&i| !ctx.players[i].is_spectator() && ctx.players[i].bounding_box().intersects(&area)).collect();
        for i in near {
            crate::advancement::triggers::crafter_recipe_crafted(ctx, i, recipe, &items);
        }
        ctx.level_event(None, 1049, pos, 0);
        ctx.level_event(None, 2010, pos, dir_id(dir));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::testkit::TestWorld;

    fn items_at(w: &TestWorld, x: i32, y: i32, z: i32) -> Vec<(String, i32)> {
        w.g.levels[0]
            .block_entity(BlockPos::new(x, y, z))
            .and_then(|b| b.logic.container_ref())
            .map(|v| v.iter().filter(|s| !s.is_empty()).map(|s| (s.item_name().to_owned(), s.count)).collect())
            .unwrap_or_default()
    }

    fn dropped(w: &TestWorld, name: &str) -> i32 {
        let area = crate::physics::Aabb::new(-16.0, -64.0, -16.0, 16.0, 0.0, 16.0);
        let item_kind = crate::entity::types::kind("minecraft:item");
        let mut n = 0;
        w.g.levels[0].entities.query(&area, |_, x| {
            if x.base.kind == item_kind
                && let Some(it) = x.logic_as::<crate::entity::types::item::ItemEntity>()
                && it.item.item_name() == name
            {
                n += it.item.count;
            }
            true
        });
        n
    }

    /// A crafter facing a chest crafts on a rising redstone edge 4 ticks later, keeps the
    /// `crafting` state for 6 ticks, drops the result without a container in front and fails
    /// quietly once empty.
    #[test]
    fn crafter_crafts_into_a_chest_and_drops_otherwise() {
        let Some(mut w) = TestWorld::flat(1) else { return };
        let y = -60;
        let planks = |s: u8| format!("{{Slot:{s}b,id:\"minecraft:oak_planks\",count:2}}");
        w.set(
            0,
            y,
            0,
            &format!("minecraft:crafter[orientation=east_up]{{Items:[{},{},{},{}]}}", planks(0), planks(1), planks(3), planks(4)),
        );
        w.set(1, y, 0, "minecraft:chest");
        w.set(-1, y, 0, "minecraft:redstone_block");
        assert!(props::TRIGGERED.bool(w.block(0, y, 0)), "crafter triggered: {}", w.state_string(0, y, 0));
        w.ticks(3);
        assert!(items_at(&w, 1, y, 0).is_empty(), "nothing before the 4-tick delay");
        w.ticks(2);
        assert_eq!(items_at(&w, 1, y, 0), vec![("minecraft:crafting_table".to_owned(), 1)]);
        assert_eq!(items_at(&w, 0, y, 0).iter().map(|(_, c)| *c).sum::<i32>(), 4, "one plank used per slot");
        assert!(props::CRAFTING.bool(w.block(0, y, 0)), "crafting state: {}", w.state_string(0, y, 0));
        w.ticks(7);
        assert!(!props::CRAFTING.bool(w.block(0, y, 0)));
        // no container in front: the result is dropped as an item entity
        w.set(-1, y, 0, "minecraft:air");
        assert!(!props::TRIGGERED.bool(w.block(0, y, 0)));
        w.set(1, y, 0, "minecraft:air");
        w.set(-1, y, 0, "minecraft:redstone_block");
        w.ticks(5);
        assert_eq!(dropped(&w, "minecraft:crafting_table"), 1);
        assert!(items_at(&w, 0, y, 0).is_empty(), "the second craft used the last planks");
        // an empty crafter fails without crafting
        w.set(-1, y, 0, "minecraft:air");
        w.ticks(8);
        w.set(-1, y, 0, "minecraft:redstone_block");
        w.ticks(5);
        assert!(!props::CRAFTING.bool(w.block(0, y, 0)));
        assert_eq!(dropped(&w, "minecraft:crafting_table"), 1);
    }
}
