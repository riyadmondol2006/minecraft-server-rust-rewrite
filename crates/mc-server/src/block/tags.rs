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

/// A block tag resolved once (vanilla `TagKey<Block>` + `BlockState.is(tag)`), for hot paths.
/// Resolution happens on first use after [`install`]; before that every query is `false` and
/// nothing is cached.
pub struct TagKey {
    name: &'static str,
    bits: OnceLock<Box<[u64]>>,
}

impl TagKey {
    pub const fn new(name: &'static str) -> TagKey {
        TagKey { name, bits: OnceLock::new() }
    }
    fn bits(&self) -> Option<&[u64]> {
        if let Some(b) = self.bits.get() {
            return Some(b);
        }
        let t = TAGS.get()?;
        let key = self.name.trim_start_matches('#');
        let bits = t
            .by_name
            .get(key)
            .or_else(|| t.by_name.get(&mc_registry::qualified(key)))
            .cloned()
            .unwrap_or_else(|| vec![0; t.words])
            .into_boxed_slice();
        Some(self.bits.get_or_init(|| bits))
    }
    /// vanilla `BlockState.is(TagKey<Block>)`
    #[inline]
    pub fn has(&self, b: Block) -> bool {
        let Some(bits) = self.bits() else { return false };
        let id = b.0 as usize;
        bits.get(id / 64).is_some_and(|w| w & (1 << (id % 64)) != 0)
    }
    #[inline]
    pub fn state(&self, s: BlockState) -> bool {
        self.has(s.block())
    }
    pub fn name(&self) -> &'static str {
        self.name
    }
}

/// vanilla `BlockTags` used by blocks / redstone / fluids.
pub mod keys {
    use super::TagKey;
    pub static WASHED_AWAY_BY_FLUIDS: TagKey = TagKey::new("minecraft:washed_away_by_fluids");
    pub static BLOCKS_FLUID_FLOW: TagKey = TagKey::new("minecraft:blocks_fluid_flow");
    pub static ENABLES_BUBBLE_COLUMN_DRAG_DOWN: TagKey = TagKey::new("minecraft:enables_bubble_column_drag_down");
    pub static ENABLES_BUBBLE_COLUMN_PUSH_UP: TagKey = TagKey::new("minecraft:enables_bubble_column_push_up");
    pub static BLOCKS_LAVA_FIRE_SPREAD: TagKey = TagKey::new("minecraft:blocks_lava_fire_spread");
    pub static FIRE: TagKey = TagKey::new("minecraft:fire");
    pub static INFINIBURN_OVERWORLD: TagKey = TagKey::new("minecraft:infiniburn_overworld");
    pub static INFINIBURN_NETHER: TagKey = TagKey::new("minecraft:infiniburn_nether");
    pub static INFINIBURN_END: TagKey = TagKey::new("minecraft:infiniburn_end");
    pub static SOUL_FIRE_BASE_BLOCKS: TagKey = TagKey::new("minecraft:soul_fire_base_blocks");
    pub static WOOL: TagKey = TagKey::new("minecraft:wool");
    pub static RAILS: TagKey = TagKey::new("minecraft:rails");
    pub static OCCLUDES_VIBRATION_SIGNALS: TagKey = TagKey::new("minecraft:occludes_vibration_signals");
    pub static DAMPENS_VIBRATIONS: TagKey = TagKey::new("minecraft:dampens_vibrations");
    pub static LEAVES: TagKey = TagKey::new("minecraft:leaves");
    pub static LOGS: TagKey = TagKey::new("minecraft:logs");
    pub static PREVENTS_NEARBY_LEAF_DECAY: TagKey = TagKey::new("minecraft:prevents_nearby_leaf_decay");
    pub static ICE: TagKey = TagKey::new("minecraft:ice");
    pub static SNOW: TagKey = TagKey::new("minecraft:snow");
    pub static DIRT: TagKey = TagKey::new("minecraft:dirt");
    pub static SAND: TagKey = TagKey::new("minecraft:sand");
    pub static CROPS: TagKey = TagKey::new("minecraft:crops");
    pub static SUPPORTS_VEGETATION: TagKey = TagKey::new("minecraft:supports_vegetation");
    pub static SUPPORTS_CROPS: TagKey = TagKey::new("minecraft:supports_crops");
    pub static SUPPORTS_SUGAR_CANE: TagKey = TagKey::new("minecraft:supports_sugar_cane");
    pub static SUPPORTS_SUGAR_CANE_ADJACENTLY: TagKey = TagKey::new("minecraft:supports_sugar_cane_adjacently");
    pub static SUPPORTS_CACTUS: TagKey = TagKey::new("minecraft:supports_cactus");
    pub static SUPPORTS_BAMBOO: TagKey = TagKey::new("minecraft:supports_bamboo");
    pub static WALL_POST_OVERRIDE: TagKey = TagKey::new("minecraft:wall_post_override");
    pub static PRESSURE_PLATES: TagKey = TagKey::new("minecraft:pressure_plates");
    pub static BUTTONS: TagKey = TagKey::new("minecraft:buttons");
    pub static TRAPDOORS: TagKey = TagKey::new("minecraft:trapdoors");
    pub static DOORS: TagKey = TagKey::new("minecraft:doors");
    pub static LIGHTNING_RODS: TagKey = TagKey::new("minecraft:lightning_rods");
    pub static REDSTONE_ORES: TagKey = TagKey::new("minecraft:redstone_ores");
    pub static CORALS: TagKey = TagKey::new("minecraft:corals");
    pub static WALL_CORALS: TagKey = TagKey::new("minecraft:wall_corals");
    pub static CORAL_BLOCKS: TagKey = TagKey::new("minecraft:coral_blocks");
    pub static CAMPFIRES: TagKey = TagKey::new("minecraft:campfires");
    pub static CANDLES: TagKey = TagKey::new("minecraft:candles");
    pub static CANDLE_CAKES: TagKey = TagKey::new("minecraft:candle_cakes");
    pub static SHULKER_BOXES: TagKey = TagKey::new("minecraft:shulker_boxes");
    pub static ANVIL: TagKey = TagKey::new("minecraft:anvil");
    pub static BEDS: TagKey = TagKey::new("minecraft:beds");
    pub static SUPPORTS_DRY_VEGETATION: TagKey = TagKey::new("minecraft:supports_dry_vegetation");
    pub static SUPPORTS_WITHER_ROSE: TagKey = TagKey::new("minecraft:supports_wither_rose");
    pub static SUPPORTS_NETHER_WART: TagKey = TagKey::new("minecraft:supports_nether_wart");
    pub static SUPPORTS_NETHER_SPROUTS: TagKey = TagKey::new("minecraft:supports_nether_sprouts");
    pub static SUPPORTS_WARPED_ROOTS: TagKey = TagKey::new("minecraft:supports_warped_roots");
    pub static SUPPORTS_CRIMSON_ROOTS: TagKey = TagKey::new("minecraft:supports_crimson_roots");
    pub static SUPPORTS_WARPED_FUNGUS: TagKey = TagKey::new("minecraft:supports_warped_fungus");
    pub static SUPPORTS_CRIMSON_FUNGUS: TagKey = TagKey::new("minecraft:supports_crimson_fungus");
    pub static SUPPORTS_AZALEA: TagKey = TagKey::new("minecraft:supports_azalea");
    pub static SUPPORTS_MANGROVE_PROPAGULE: TagKey = TagKey::new("minecraft:supports_mangrove_propagule");
    pub static SUPPORTS_HANGING_MANGROVE_PROPAGULE: TagKey = TagKey::new("minecraft:supports_hanging_mangrove_propagule");
    pub static SUPPORTS_LILY_PAD: TagKey = TagKey::new("minecraft:supports_lily_pad");
    pub static SUPPORTS_SMALL_DRIPLEAF: TagKey = TagKey::new("minecraft:supports_small_dripleaf");
    pub static SUPPORTS_PUMPKIN_STEM: TagKey = TagKey::new("minecraft:supports_pumpkin_stem");
    pub static SUPPORTS_MELON_STEM: TagKey = TagKey::new("minecraft:supports_melon_stem");
    pub static SUPPORTS_PUMPKIN_STEM_FRUIT: TagKey = TagKey::new("minecraft:supports_pumpkin_stem_fruit");
    pub static SUPPORTS_MELON_STEM_FRUIT: TagKey = TagKey::new("minecraft:supports_melon_stem_fruit");
    pub static CANNOT_SUPPORT_SEAGRASS: TagKey = TagKey::new("minecraft:cannot_support_seagrass");
    pub static SUPPORT_OVERRIDE_CACTUS_FLOWER: TagKey = TagKey::new("minecraft:support_override_cactus_flower");
    pub static OVERRIDES_MUSHROOM_LIGHT_REQUIREMENT: TagKey = TagKey::new("minecraft:overrides_mushroom_light_requirement");
    pub static GROWS_CROPS: TagKey = TagKey::new("minecraft:grows_crops");
    pub static MAINTAINS_FARMLAND: TagKey = TagKey::new("minecraft:maintains_farmland");
    pub static UNDERWATER_BONEMEALS: TagKey = TagKey::new("minecraft:underwater_bonemeals");
    pub static ICE_MELTS_WHEN_DESTROYED_ABOVE: TagKey = TagKey::new("minecraft:ice_melts_when_destroyed_above");
    pub static CANNOT_SUPPORT_SNOW_LAYER: TagKey = TagKey::new("minecraft:cannot_support_snow_layer");
    pub static SUPPORT_OVERRIDE_SNOW_LAYER: TagKey = TagKey::new("minecraft:support_override_snow_layer");
    pub static SUPPORTS_COCOA: TagKey = TagKey::new("minecraft:supports_cocoa");
    pub static SUPPORTS_CHORUS_PLANT: TagKey = TagKey::new("minecraft:supports_chorus_plant");
    pub static SUPPORTS_CHORUS_FLOWER: TagKey = TagKey::new("minecraft:supports_chorus_flower");
    pub static CANNOT_SUPPORT_KELP: TagKey = TagKey::new("minecraft:cannot_support_kelp");
    pub static SUPPORTS_BIG_DRIPLEAF: TagKey = TagKey::new("minecraft:supports_big_dripleaf");
    pub static CORAL_PLANTS: TagKey = TagKey::new("minecraft:coral_plants");
}
