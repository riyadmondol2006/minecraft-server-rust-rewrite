//! Player progress: statistics (`ServerStatsCounter`, `world/stats/<uuid>.json`), the recipe
//! book (`ServerRecipeBook`, saved in the player NBT) and advancements
//! (`PlayerAdvancements`, `world/advancements/<uuid>.json`).
//!
//! State is kept per player UUID on the tick thread; `install(world_dir)` is called at startup.
//!
//! OWNERSHIP: agent C.

pub mod progress;
pub mod recipe_book;
pub mod recipe_display;
pub mod stats;
pub mod tree;
pub mod triggers;

use std::path::PathBuf;

use parking_lot::Mutex;

static WORLD: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Remember the world directory (startup).
pub fn install(world: PathBuf) {
    *WORLD.lock() = Some(world);
}

pub fn world_dir() -> Option<PathBuf> {
    WORLD.lock().clone()
}
