//! Runtime access to vanilla data-pack resources and data-driven registries.
//!
//! OWNER: data/storage agent. The [`ResourceSource`] trait is a stable cross-crate interface.

pub mod source;

pub use source::{DirSource, ResourceSource};
mod archive;
mod data;
mod features;
mod repository;
pub mod netcodec;
mod order;
mod pack;
pub use archive::JarSource;
pub use data::*;
pub use order::*;
pub use features::*;
pub use pack::{DATA_PACK_FORMAT, PackCompatibility, PackFormat, PackStack};
pub use repository::*;
