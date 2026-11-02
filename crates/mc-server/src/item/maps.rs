//! Map items (vanilla `MapItem`, `MapItemSavedData`): the parts menus need.
//!
//! Map saved data (`data/map_<id>.dat`) is not read yet: [`saved_data`] answers `None` (the
//! cartography table then shows no result, as vanilla does for an unknown map) and
//! [`on_crafted_post_process`] leaves the stack unchanged; both log `unimplemented:` once.
//!
//! OWNERSHIP: agent C.

use crate::game::ctx::Ctx;
use crate::item::ItemStack;

/// The fields of `MapItemSavedData` the cartography table reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapInfo {
    pub scale: i32,
    pub locked: bool,
}

fn once(what: &'static str) {
    use std::sync::Mutex;
    static SEEN: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let mut s = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !s.contains(&what) {
        s.push(what);
        tracing::warn!("unimplemented: {what}");
    }
}

/// vanilla `MapItem.getSavedData(stack, level)`
pub fn saved_data(_ctx: &Ctx, map: &ItemStack) -> Option<MapInfo> {
    if map.has_component("minecraft:map_id") {
        once("map saved data (data/map_<id>.dat) for cartography tables");
    }
    None
}

/// vanilla `MapItem.onCraftedPostProcess` (`map_post_processing`: lock / scale copies)
pub fn on_crafted_post_process(_ctx: &mut Ctx, stack: &mut ItemStack) {
    if stack.has_component("minecraft:map_post_processing") {
        once("map post-processing (lock/scale) of crafted maps");
    }
}
