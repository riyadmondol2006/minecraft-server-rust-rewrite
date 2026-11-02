//! Bone meal, block side: vanilla `BonemealableBlock` dispatch, `BoneMealItem.growCrop`,
//! `BoneMealItem.growWaterPlant` and `BoneMealItem.useOn` (for the item dispatch, agent C's, and
//! dispensers). Each block's own rules are its behaviour's `is_valid_bonemeal_target` /
//! `is_bonemeal_success` / `perform_bonemeal`.
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction};

use super::tags::keys;
use super::vanilla::{IF_BONEMEALABLE_BLOCK, INTERFACES};
use super::{BlockHit, HORIZONTAL, InteractionResult, PosExt, behaviour, ids as B, props, shapes};
use crate::game::ctx::Ctx;

/// vanilla `BonemealableBlock.BonemealSource`
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    Interaction,
    Mob,
}

/// `block instanceof BonemealableBlock`
pub fn is_bonemealable(b: Block) -> bool {
    INTERFACES.get(b.0 as usize).is_some_and(|i| i & IF_BONEMEALABLE_BLOCK != 0)
}

/// vanilla `BoneMealItem.growCrop`: `true` when the block was a valid target (the caller then
/// shrinks the stack by one, like vanilla on the server).
pub fn grow_crop(ctx: &mut Ctx, pos: BlockPos, source: Source) -> bool {
    let state = ctx.block_state(pos);
    if !is_bonemealable(state.block()) {
        return false;
    }
    let b = behaviour(state.block());
    if !b.is_valid_bonemeal_target(state, ctx, pos, source) {
        return false;
    }
    if b.is_bonemeal_success(state, ctx, pos, source) {
        b.perform_bonemeal(state, ctx, pos, source);
    }
    true
}

/// A random element of a block tag (vanilla `BuiltInRegistries.BLOCK.getRandomElementOf`:
/// `list.get(random.nextInt(size))` over the tag in its resolved order).
fn random_block_of(ctx: &mut Ctx, tag: &str) -> Option<BlockState> {
    let ids = crate::item::resources::get().tag_ids("minecraft:block", tag).cloned()?;
    if ids.is_empty() {
        return None;
    }
    let i = ctx.level.random.next_int_bound(ids.len() as i32) as usize;
    ((ids[i] as usize) < Block::COUNT).then(|| Block(ids[i] as u16).default_state())
}

/// `level.getBiome(pos).is(BiomeTags.PRODUCES_CORALS_FROM_BONEMEAL)`
fn produces_corals(ctx: &Ctx, pos: BlockPos) -> bool {
    let biome = ctx.biome_at(pos) as usize;
    let Some(data) = crate::data::installed() else { return false };
    let Some(name) = data.biome_names.get(biome) else { return false };
    let res = crate::item::resources::get();
    let (Some(ids), Some(names)) = (
        res.tag_ids("minecraft:worldgen/biome", "minecraft:produces_corals_from_bonemeal"),
        res.registry_names.get("minecraft:worldgen/biome"),
    ) else {
        return false;
    };
    ids.iter().any(|&i| names.get(i as usize) == Some(name))
}

/// vanilla `BoneMealItem.growWaterPlant` (seagrass, and corals in warm oceans): `true` when
/// `pos` is full water (the caller shrinks the stack).
pub fn grow_water_plant(ctx: &mut Ctx, pos: BlockPos, clicked_face: Option<Direction>) -> bool {
    if ctx.block_state(pos).block() != B::WATER || !ctx.fluid_state(pos).is_full() {
        return false;
    }
    'attempts: for j in 0..128 {
        let mut test = pos;
        let mut grow = B::SEAGRASS.default_state();
        let mut i = 0;
        loop {
            if i < j / 16 {
                let r = &mut ctx.level.random;
                let dx = r.next_int_bound(3) - 1;
                let dy = ((r.next_int_bound(3) - 1) * r.next_int_bound(3)) / 2;
                let dz = r.next_int_bound(3) - 1;
                test = test.offset(dx, dy, dz);
                if shapes::is_collision_shape_full_block(ctx.block_state(test), test) {
                    continue 'attempts;
                }
                i += 1;
                continue;
            }
            if produces_corals(ctx, test) {
                if j == 0 && is_horizontal(clicked_face) {
                    if let Some(s) = random_block_of(ctx, "minecraft:wall_corals") {
                        grow = s;
                    }
                    if let Some(face) = clicked_face
                        && props::FACING.has(grow)
                    {
                        grow = props::FACING.with_dir(grow, face);
                    }
                } else if ctx.level.random.next_int_bound(4) == 0
                    && let Some(s) = random_block_of(ctx, "minecraft:underwater_bonemeals")
                {
                    grow = s;
                }
            }
            if keys::WALL_CORALS.state(grow) && props::FACING.has(grow) {
                let mut d = 0;
                while !behaviour(grow.block()).can_survive(grow, ctx, test) && d < 4 {
                    let dir = HORIZONTAL[ctx.level.random.next_int_bound(4) as usize];
                    grow = props::FACING.with_dir(grow, dir);
                    d += 1;
                }
            }
            if !behaviour(grow.block()).can_survive(grow, ctx, test) {
                continue 'attempts;
            }
            let here = ctx.block_state(test);
            if here.block() == B::WATER && ctx.fluid_state(test).is_full() {
                ctx.set_block_and_update(test, grow);
                continue 'attempts;
            }
            if here.block() == B::SEAGRASS
                && behaviour(B::SEAGRASS).is_valid_bonemeal_target(here, ctx, test, Source::Interaction)
                && ctx.level.random.next_int_bound(10) == 0
            {
                behaviour(B::SEAGRASS).perform_bonemeal(here, ctx, test, Source::Interaction);
            }
            continue 'attempts;
        }
    }
    true
}

fn is_horizontal(face: Option<Direction>) -> bool {
    face.is_some_and(|f| !matches!(f, Direction::Up | Direction::Down))
}

/// vanilla `BoneMealItem.useOn` for player `i` holding bone meal in `main_hand` (the stack is
/// shrunk here unless the player has infinite materials, like `ItemStack.shrink` in creative
/// being undone by the caller).
pub fn use_on(ctx: &mut Ctx, i: usize, main_hand: bool, hit: &BlockHit) -> InteractionResult {
    let pos = hit.pos;
    let shrink = |ctx: &mut Ctx| {
        let p = &mut ctx.players[i];
        let slot = if main_hand { p.selected_storage_slot() } else { crate::game::player::OFFHAND_SLOT };
        let it = &mut p.inventory[slot];
        if !it.is_empty() {
            it.count -= 1;
            if it.count <= 0 {
                *it = crate::item::ItemStack::EMPTY;
            }
        }
    };
    if grow_crop(ctx, pos, Source::Interaction) {
        shrink(ctx);
        // causeUseVibration(ITEM_INTERACT_FINISH); levelEvent(PARTICLES_AND_SOUND_PLANT_GROWTH, pos, 15)
        ctx.game_event(super::game_event::ITEM_INTERACT_FINISH, pos, Some(super::game_event::EventSource::Player(i)));
        ctx.level_event(None, 1505, pos, 15);
        return InteractionResult::SuccessServer;
    }
    let clicked = ctx.block_state(pos);
    let relative = pos.relative(hit.face);
    if shapes::is_face_sturdy(clicked, pos, hit.face) && grow_water_plant(ctx, relative, Some(hit.face)) {
        shrink(ctx);
        ctx.game_event(super::game_event::ITEM_INTERACT_FINISH, relative, Some(super::game_event::EventSource::Player(i)));
        ctx.level_event(None, 1505, relative, 15);
        return InteractionResult::Success;
    }
    InteractionResult::Pass
}
