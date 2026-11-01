//! Block tags as per-block bitsets for hot paths (`BlockState.is(TagKey)`).
//!
//! Tags come from the loaded data pack (`GameData::block_tags`, possibly customised); they are
//! installed once at startup by `Game::new` ([`install`]). Before installation every query is
//! `false` (unit tests that need tags call [`install`] with the vanilla data).
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use std::collections::HashMap;
use std::sync::OnceLock;

use mc_data::{Block, BlockState};

struct Tags {
    words: usize,
    by_name: HashMap<String, Vec<u64>>,
}

static TAGS: OnceLock<Tags> = OnceLock::new();

/// Install the block tags of the running data pack (first call wins; later calls with other
/// data are ignored and logged).
pub fn install(block_tags: &HashMap<String, Vec<u32>>) {
    let words = Block::COUNT.div_ceil(64);
    let mut by_name = HashMap::with_capacity(block_tags.len());
    for (name, ids) in block_tags {
        let mut bits = vec![0u64; words];
        for &id in ids {
            if (id as usize) < Block::COUNT {
                bits[id as usize / 64] |= 1 << (id % 64);
            }
        }
        // names are stored qualified, without '#'
        let key = mc_registry::qualified(name.trim_start_matches('#'));
        by_name.insert(key, bits);
    }
    if TAGS.set(Tags { words, by_name }).is_err() {
        tracing::debug!("block tags already installed; keeping the first set");
    }
}

/// vanilla `BlockState.is(TagKey<Block>)`; `tag` like `"minecraft:fences"` (or `"#..."`).
pub fn has(block: Block, tag: &str) -> bool {
    let Some(t) = TAGS.get() else { return false };
    let id = block.0 as usize;
    if id / 64 >= t.words {
        return false;
    }
    let key = tag.trim_start_matches('#');
    let bits = match t.by_name.get(key) {
        Some(b) => b,
        None => match t.by_name.get(&mc_registry::qualified(key)) {
            Some(b) => b,
            None => return false,
        },
    };
    bits[id / 64] & (1 << (id % 64)) != 0
}

/// [`has`] for a state.
#[inline]
pub fn state_has(state: BlockState, tag: &str) -> bool {
    has(state.block(), tag)
}

/// Whether tags have been installed (diagnostics).
pub fn installed() -> bool {
    TAGS.get().is_some()
}
