//! Every vanilla fix after DataVersion 2852, in `DataFixers.addFixers` order.

mod attributes;
mod blockpos;
mod blockpos_inline;
mod components;
mod effects;
mod gamerules;
mod level;
mod particles;
pub mod util;
mod v1_19;
mod v1_20;
mod v1_21;
pub mod v1_21_5;
mod v26;
mod variants;

use crate::engine::Fix;
use std::sync::OnceLock;

pub fn all() -> &'static [Fix] {
    static F: OnceLock<Vec<Fix>> = OnceLock::new();
    F.get_or_init(|| {
        let mut v = Vec::new();
        v1_19::fixes(&mut v);
        v1_20::fixes(&mut v);
        v1_21::fixes(&mut v);
        v1_21_5::fixes(&mut v);
        v26::fixes(&mut v);
        // stable: keeps registration order within a version key
        v.sort_by_key(|f: &Fix| f.key);
        v
    })
}
