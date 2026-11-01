//! vanilla `GameEvent`s posted by blocks (`Level.gameEvent(source, event, pos)`).
//!
//! OWNERSHIP: agent B (dispatch to vibration listeners); entity listeners (allays, wardens)
//! are agent A's.
//!
//! Dispatch (vanilla `GameEventDispatcher.post`) goes to the registered vibration listeners;
//! mcrs does not have listeners yet (sculk sensors / shriekers are not implemented), so posted
//! events currently reach no one — which is what vanilla does when no listener is in range.

use mc_protocol::types::BlockPos;

use crate::game::ctx::Ctx;

pub const BLOCK_ACTIVATE: &str = "minecraft:block_activate";
pub const BLOCK_ATTACH: &str = "minecraft:block_attach";
pub const BLOCK_CHANGE: &str = "minecraft:block_change";
pub const BLOCK_CLOSE: &str = "minecraft:block_close";
pub const BLOCK_DEACTIVATE: &str = "minecraft:block_deactivate";
pub const BLOCK_DESTROY: &str = "minecraft:block_destroy";
pub const BLOCK_DETACH: &str = "minecraft:block_detach";
pub const BLOCK_OPEN: &str = "minecraft:block_open";
pub const BLOCK_PLACE: &str = "minecraft:block_place";
pub const CONTAINER_CLOSE: &str = "minecraft:container_close";
pub const CONTAINER_OPEN: &str = "minecraft:container_open";
pub const DRIP_LAVA: &str = "minecraft:drip_lava_into_cauldron";
pub const DRIP_WATER: &str = "minecraft:drip_water_into_cauldron";
pub const FLUID_PICKUP: &str = "minecraft:fluid_pickup";
pub const ITEM_INTERACT_FINISH: &str = "minecraft:item_interact_finish";
pub const FLUID_PLACE: &str = "minecraft:fluid_place";
pub const NOTE_BLOCK_PLAY: &str = "minecraft:note_block_play";
pub const PISTON_CONTRACT: &str = "minecraft:piston_contract";
pub const PISTON_EXTEND: &str = "minecraft:piston_extend";
pub const PRIME_FUSE: &str = "minecraft:prime_fuse";
pub const SCULK_SENSOR_TENDRILS_CLICKING: &str = "minecraft:sculk_sensor_tendrils_clicking";
pub const LIGHTNING_STRIKE: &str = "minecraft:lightning_strike";

/// Who caused a game event (vanilla `GameEvent.Context.sourceEntity`).
#[derive(Clone, Copy, Debug)]
pub enum EventSource {
    Player(usize),
    Entity(crate::entity::Handle),
}

impl Ctx<'_> {
    /// vanilla `Level.gameEvent(source, event, pos)` (at the block centre).
    pub fn game_event(&mut self, event: &'static str, pos: BlockPos, source: Option<EventSource>) {
        let _ = (event, pos, source);
    }
}
