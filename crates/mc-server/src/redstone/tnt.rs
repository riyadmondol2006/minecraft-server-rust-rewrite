//! vanilla `TntBlock` (priming by redstone, fire, players; explosion chain priming).
//!
//! OWNERSHIP: agent B. The `PrimedTnt` entity and the explosion are agent A's: priming creates
//! the entity through `entity::types::create("minecraft:tnt")` with the vanilla constructor's
//! position and random kick; while that type is not simulated, priming is refused (the block
//! stays) and reported once.

use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Vec3};

use crate::block::{BlockBehaviour, Orientation, props};
use crate::game::ctx::{Ctx, sound_source};

pub struct Tnt;
pub static TNT: Tnt = Tnt;

/// vanilla `TntBlock.prime(level, pos, source, itemStack)`: `player` is the igniting player
/// (adventure-mode checks are agent C's item rules).
pub fn prime(ctx: &mut Ctx, pos: BlockPos, player: Option<usize>) -> bool {
    if !ctx.rule_bool("minecraft:tnt_explodes") {
        return false;
    }
    let kind = crate::entity::types::kind("minecraft:tnt");
    let seed = ctx.level.random.next_long();
    let Some(logic) = crate::entity::types::create(kind, seed) else {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!("unimplemented: PrimedTnt entity (agent A); TNT at {pos:?} not primed"));
        return false;
    };
    let (x, y, z) = (pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5);
    let mut e = crate::entity::Entity::new(kind, ctx.ids.allocate(), Vec3::new(x, y, z), logic);
    // vanilla PrimedTnt(level, x, y, z, owner): random kick from the level random
    let rot = ctx.level.random.next_double() * 6.2831854820251465;
    e.base.delta = Vec3::new(-rot.sin() * 0.02, 0.20000000298023224, -rot.cos() * 0.02);
    e.base.old_pos = Vec3::new(x, y, z);
    let _ = player;
    ctx.add_fresh_entity(e);
    ctx.play_sound(None, Vec3::new(x, y, z), "minecraft:entity.tnt.primed", sound_source::BLOCKS, 1.0, 1.0);
    ctx.game_event(crate::block::game_event::PRIME_FUSE, pos, None);
    true
}

impl BlockBehaviour for Tnt {
    fn class_name(&self) -> &'static str {
        "TntBlock"
    }
    fn on_place(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, old: BlockState, _moved: bool) {
        if old.block() != state.block() && ctx.has_neighbor_signal(pos) && prime(ctx, pos, None) {
            ctx.remove_block(pos, false);
        }
    }
    fn neighbor_changed(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, _changed: Block, _o: Option<Orientation>, _moved: bool) {
        if ctx.has_neighbor_signal(pos) && prime(ctx, pos, None) {
            ctx.remove_block(pos, false);
        }
    }
    fn player_will_destroy(&self, ctx: &mut Ctx, pos: BlockPos, state: BlockState, player: usize) -> BlockState {
        if !ctx.players[player].has_infinite_materials() && props::UNSTABLE.bool(state) {
            prime(ctx, pos, Some(player));
        }
        crate::block::player_will_destroy_default(ctx, pos, state, player)
    }
}
