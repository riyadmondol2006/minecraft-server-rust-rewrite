//! vanilla `FireBlock` flammability (`FireBlock.bootStrap` ignite odds, read from the generated
//! block table) and `isValidFireLocation`.

use std::sync::OnceLock;

use mc_data::{Block, BlockState};

use super::block_classes::BLOCK_CLASSES;
use super::blocks::Dir;
use crate::region::WorldGenRegion;

fn ignite_table() -> &'static Vec<u8> {
    static T: OnceLock<Vec<u8>> = OnceLock::new();
    T.get_or_init(|| {
        let mut v = vec![0u8; Block::COUNT];
        for (name, chain) in BLOCK_CLASSES {
            if let Some(odds) = chain.split(' ').find_map(|w| w.strip_prefix("@ignite="))
                && let Some(b) = Block::from_name(&format!("minecraft:{name}"))
            {
                v[b.0 as usize] = odds.parse().unwrap_or(0);
            }
        }
        v
    })
}

/// vanilla `FireBlock.getIgniteOdds(state)` (0 for waterlogged states).
pub fn ignite_odds(s: BlockState) -> i32 {
    if s.get("waterlogged") == Some("true") {
        return 0;
    }
    ignite_table()[s.block().0 as usize] as i32
}

/// vanilla `FireBlock.isValidFireLocation`.
pub fn is_valid_fire_location(r: &WorldGenRegion, x: i32, y: i32, z: i32) -> bool {
    Dir::ALL.iter().any(|d| {
        let (dx, dy, dz) = d.step();
        ignite_odds(r.block(x + dx, y + dy, z + dz)) > 0
    })
}
