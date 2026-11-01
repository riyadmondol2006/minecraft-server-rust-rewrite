//! Runtime access to vanilla data-pack resources and data-driven registries.
//!
//! OWNER: data/storage agent. The [`ResourceSource`] trait is a stable cross-crate interface.

pub mod source;

pub use source::{DirSource, ResourceSource};
