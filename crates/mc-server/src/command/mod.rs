//! Commands (vanilla `net.minecraft.commands` + Brigadier): the generated vanilla command tree,
//! Brigadier parsing, all argument types, selectors, execution (`/execute` chains) and the
//! command implementations; scoreboard and command storage data, NBT paths, SNBT.
//!
//! OWNERSHIP: agent C.

pub mod args;
pub mod blocks;
pub mod cmds;
pub mod cmds_data;
pub mod cmds_loot;
pub mod cmds_misc;
pub mod cmds_score;
pub mod cmds_tp;
pub mod exec;
pub mod functions;
pub mod item_predicate;
pub mod nbt_path;
pub mod reader;
pub mod scoreboard;
pub mod selector;
pub mod snbt;
pub mod source;
pub mod storage;
pub mod suggest;
pub mod text;
pub mod tree;
pub mod tree_gen;

#[cfg(test)]
mod tests;

use std::collections::HashMap;

use parking_lot::Mutex;
use uuid::Uuid;

/// Command tags of online players (vanilla `Entity.tags` of the `ServerPlayer`), saved in the
/// player data as `Tags` (see `game/inventory.rs`).
static PLAYER_TAGS: Mutex<Option<HashMap<Uuid, Vec<String>>>> = Mutex::new(None);

pub fn player_tags(id: &Uuid) -> Vec<String> {
    PLAYER_TAGS.lock().as_ref().and_then(|m| m.get(id).cloned()).unwrap_or_default()
}

pub fn with_player_tags<R>(id: &Uuid, f: impl FnOnce(&mut Vec<String>) -> R) -> R {
    let mut g = PLAYER_TAGS.lock();
    let m = g.get_or_insert_with(HashMap::new);
    f(m.entry(*id).or_default())
}

/// Forget a player's tags (disconnect, after the player data was saved).
pub fn drop_player_tags(id: &Uuid) {
    if let Some(m) = PLAYER_TAGS.lock().as_mut() {
        m.remove(id);
    }
}
