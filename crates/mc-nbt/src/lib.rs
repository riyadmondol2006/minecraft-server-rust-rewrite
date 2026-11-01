//! Java Edition NBT.
//!
//! * [`read_named`] / [`write_named`]: file format (root tag type + name + payload), used by
//!   `level.dat`, player data and Anvil chunk payloads.
//! * [`read_network`] / [`write_network`]: network format since 1.20.2 (root type + payload, no name).
//!
//! Strings use Java's *modified UTF-8*. Reading enforces a nesting depth limit of 512 (vanilla)
//! and an optional byte quota, so untrusted network input cannot exhaust memory or stack.

mod mutf8;
mod read;
mod snbt;
mod tag;
mod write;

pub use mutf8::{decode_mutf8, encode_mutf8};
pub use read::{NbtReader, ReadLimits, read_named, read_network, read_tag_payload};
pub use snbt::{parse_snbt, to_snbt};
pub use tag::{Compound, CompoundExt, List, Tag, TagType};
pub use write::{write_named, write_network, write_tag_payload};

#[derive(Debug, thiserror::Error)]
pub enum NbtError {
    #[error("unexpected end of NBT data")]
    Eof,
    #[error("invalid tag type {0}")]
    InvalidTagType(u8),
    #[error("NBT nesting deeper than {0}")]
    TooDeep(usize),
    #[error("NBT exceeds size quota of {0} bytes")]
    TooLarge(usize),
    #[error("invalid modified UTF-8 string")]
    InvalidString,
    #[error("negative length {0}")]
    NegativeLength(i32),
    #[error("list element type mismatch")]
    ListTypeMismatch,
    #[error("SNBT parse error at {pos}: {msg}")]
    Snbt { pos: usize, msg: String },
}

pub type Result<T> = std::result::Result<T, NbtError>;

#[cfg(test)]
mod tests;
