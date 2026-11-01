//! Bounded Anvil and gzip-NBT storage for DataVersion 5023.
mod chunk;
mod files;
pub mod gamerules;
mod level;
mod newworld;
mod poi;
mod region;
mod saved;
pub mod seed;
mod validate;
mod worldgen;
pub use chunk::*;
pub use files::*;
pub use gamerules::{GameRules, RuleValue};
pub use level::*;
pub use newworld::*;
pub use poi::*;
pub use region::*;
pub use saved::*;
pub use seed::{SeedInput, parse_seed};
pub use validate::*;
pub use worldgen::*;
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Nbt(#[from] mc_nbt::NbtError),
    #[error("invalid world data: {0}")]
    Invalid(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error(
        "DataVersion {0} is unsupported; expected 5023 (older worlds require DataFixerUpper upgrades)"
    )]
    Version(i32),
}
pub type Result<T> = std::result::Result<T, Error>;
pub const DATA_VERSION: i32 = 5023;
pub const MAX_NBT_BYTES: usize = 64 * 1024 * 1024;
pub(crate) fn invalid(s: impl Into<String>) -> Error {
    Error::Invalid(s.into())
}
pub fn check_version(c: &mc_nbt::Compound) -> Result<()> {
    match c.get("DataVersion") {
        Some(mc_nbt::Tag::Int(DATA_VERSION)) => Ok(()),
        Some(mc_nbt::Tag::Int(v)) => Err(Error::Version(*v)),
        _ => Err(invalid("missing DataVersion")),
    }
}
pub fn decode_nbt(bytes: &[u8]) -> Result<mc_nbt::Compound> {
    let (_, tag, used) = mc_nbt::read_named(
        bytes,
        mc_nbt::ReadLimits {
            max_depth: 128,
            max_bytes: MAX_NBT_BYTES,
        },
    )?;
    if used != bytes.len() {
        return Err(invalid("trailing NBT bytes"));
    }
    match tag {
        mc_nbt::Tag::Compound(c) => Ok(c),
        _ => Err(invalid("NBT root is not compound")),
    }
}
pub fn encode_nbt(c: &mc_nbt::Compound) -> Vec<u8> {
    let mut bytes = Vec::new();
    mc_nbt::write_named(&mut bytes, "", &mc_nbt::Tag::Compound(c.clone()));
    bytes
}
