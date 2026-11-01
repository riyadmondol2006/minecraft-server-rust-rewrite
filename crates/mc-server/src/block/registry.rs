//! Binding of behaviours to blocks through the vanilla class hierarchy (see [`super::classes`]).
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use std::sync::OnceLock;

use mc_data::{Block, BlockState};

use super::BlockBehaviour;
use super::classes::{BLOCK_CLASSES, CLASS_NAMES};

struct Table {
    by_block: Vec<&'static dyn BlockBehaviour>,
    custom_collision: Vec<bool>,
}

fn table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| {
        let bindings = super::behaviours::bindings();
        let mut by_block = Vec::with_capacity(BLOCK_CLASSES.len());
        for chain in BLOCK_CLASSES {
            let b = chain
                .iter()
                .find_map(|&c| {
                    let name = CLASS_NAMES[c as usize];
                    bindings.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
                })
                .unwrap_or(&super::behaviours::DEFAULT as &'static dyn BlockBehaviour);
            by_block.push(b);
        }
        let custom_collision = by_block.iter().map(|b| b.has_custom_collision()).collect();
        Table { by_block, custom_collision }
    })
}

/// The behaviour of a block (most specific bound vanilla class; [`super::behaviours::DEFAULT`]
/// otherwise).
#[inline]
pub fn behaviour(b: Block) -> &'static dyn BlockBehaviour {
    table().by_block.get(b.0 as usize).copied().unwrap_or(&super::behaviours::DEFAULT)
}

#[inline]
pub fn has_custom_collision(s: BlockState) -> bool {
    table().custom_collision.get(s.block().0 as usize).copied().unwrap_or(false)
}

/// Whether `block`'s vanilla class is `class` or a subclass of it (`instanceof`).
pub fn is_instance(block: Block, class: &str) -> bool {
    BLOCK_CLASSES.get(block.0 as usize).is_some_and(|chain| chain.iter().any(|&c| CLASS_NAMES[c as usize] == class))
}

/// Whether an item's vanilla class is `class` or a subclass of it.
pub fn item_is_instance(item: i32, class: &str) -> bool {
    super::classes::ITEM_CLASSES
        .get(item as usize)
        .is_some_and(|chain| chain.iter().any(|&c| CLASS_NAMES[c as usize] == class))
}

/// vanilla `Block.asItem()` (item registry id).
pub fn block_item(b: Block) -> i32 {
    super::classes::BLOCK_ITEM.get(b.0 as usize).copied().unwrap_or(0) as i32
}

/// vanilla block movement constants: (friction, speed_factor, jump_factor, bounce_restitution).
pub fn movement(b: Block) -> (f32, f32, f32, f32) {
    super::classes::BLOCK_MOVEMENT.get(b.0 as usize).copied().unwrap_or((0.6, 1.0, 1.0, 0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_match_mc_data() {
        assert_eq!(super::super::classes::BLOCK_COUNT, Block::COUNT);
        assert_eq!(super::super::classes::ITEM_COUNT, mc_data::registries::ITEM.len());
        let sand = Block::from_name("sand").unwrap();
        assert!(is_instance(sand, "FallingBlock"));
        assert!(!is_instance(Block::from_name("stone").unwrap(), "FallingBlock"));
        assert_eq!(block_item(Block::from_name("wall_torch").unwrap()), mc_data::registries::ITEM.id_of("torch").unwrap() as i32);
        let (friction, ..) = movement(Block::from_name("ice").unwrap());
        assert_eq!(friction, 0.98);
        assert_eq!(movement(Block::from_name("slime_block").unwrap()).3, 1.0);
    }
}
