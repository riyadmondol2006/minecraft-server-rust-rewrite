//! Vanilla data tables generated from the official server's data-generator reports.
//!
//! Regenerate with `tools/extract-data.sh path/to/server.jar`.

pub mod block;
pub mod registry;
pub mod properties;
pub use properties::{Aabb, FluidState, Item, EntityKind};

#[rustfmt::skip]
pub mod generated {
    pub mod blocks;
    pub mod packets;
    pub mod registries;
    pub mod version;
    pub mod properties;
}

pub use block::{Block, BlockState, PropertyDef};
pub use generated::packets;
pub use generated::registries;
pub use generated::version::*;
pub use registry::StaticRegistry;
