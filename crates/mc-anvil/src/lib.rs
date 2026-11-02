//! Bounded Anvil and gzip-NBT storage for DataVersion 5023.
mod atomic;
mod chunk;
mod files;
pub mod gamerules;
mod level;
mod newworld;
mod player;
mod poi;
mod region;
mod saved;
pub mod seed;
mod validate;
mod worldgen;
pub use atomic::*;
pub use chunk::*;
pub use files::*;
pub use gamerules::{GameRules, RuleValue};
pub use level::*;
use mc_nbt::{Compound, Tag};
pub use newworld::*;
pub use player::*;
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
    #[error("DataVersion {0} is unsupported; expected 5023 (older worlds require DataFixerUpper upgrades)")]
    Version(i32),
    /// A stored record is damaged (truncated region tail, invalid header entry, missing stream).
    /// The original bytes are left untouched; callers must not treat this as "absent".
    #[error("corrupt record: {0}")]
    Corrupt(String),
    /// A configured size/depth limit was exceeded (the data may be valid for vanilla).
    #[error("limit exceeded: {0}")]
    TooLarge(String),
    /// A write was refused because it would replace data that could not be read or that has a
    /// different DataVersion (use the explicit `*_replacing` APIs after an upgrade/repair).
    #[error("refusing to overwrite: {0}")]
    Protected(String),
    /// A pre-26.x on-disk layout (e.g. `playerdata/`) that needs vanilla's file fixers.
    #[error("legacy world layout needs an upgrade: {0}")]
    LegacyLayout(String),
}
pub type Result<T> = std::result::Result<T, Error>;
pub const DATA_VERSION: i32 = 5023;
/// Default maximum decompressed size of one NBT record (chunk, player, saved data).
pub const MAX_NBT_BYTES: usize = 64 * 1024 * 1024;
/// vanilla: `NbtAccounter` stack depth (`MAX_STACK_DEPTH = 512`).
pub const MAX_NBT_DEPTH: usize = 512;
/// Default accounted-memory quota (mc-nbt accounting, like `NbtAccounter`) of one record.
pub const MAX_NBT_ACCOUNTED: usize = 256 * 1024 * 1024;

/// Decoding limits for stored NBT. Vanilla reads chunks and players with an unlimited heap
/// quota; mcrs keeps configurable bounds because the input is untrusted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Maximum decompressed bytes of one record.
    pub max_bytes: usize,
    /// Maximum accounted NBT memory (see `mc_nbt::ReadLimits::max_bytes`).
    pub max_accounted: usize,
    pub max_depth: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self { max_bytes: MAX_NBT_BYTES, max_accounted: MAX_NBT_ACCOUNTED, max_depth: MAX_NBT_DEPTH }
    }
}

pub(crate) fn invalid(s: impl Into<String>) -> Error {
    Error::Invalid(s.into())
}
pub fn check_version(c: &Compound) -> Result<()> {
    match c.get("DataVersion") {
        Some(Tag::Int(DATA_VERSION)) => Ok(()),
        Some(Tag::Int(v)) => Err(Error::Version(*v)),
        _ => Err(invalid("missing DataVersion")),
    }
}

/// `NbtUtils.getDataVersion` (`None` when absent or not an int).
pub fn data_version(c: &Compound) -> Option<i32> {
    match c.get("DataVersion") {
        Some(Tag::Int(v)) => Some(*v),
        _ => None,
    }
}

/// How a stored record's DataVersion relates to 26.3 (5023).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionStatus {
    Current,
    /// Written by an older version: vanilla upgrades it with DataFixerUpper when loaded.
    Older(i32),
    /// Written by a newer version (vanilla loads it without a downgrade).
    Newer(i32),
    /// No DataVersion (vanilla treats it as very old, version -1 or a per-type default).
    Missing,
}
pub fn version_status(c: &Compound) -> VersionStatus {
    match data_version(c) {
        Some(DATA_VERSION) => VersionStatus::Current,
        Some(v) if v < DATA_VERSION => VersionStatus::Older(v),
        Some(v) => VersionStatus::Newer(v),
        None => VersionStatus::Missing,
    }
}

/// A record that was read successfully, typed only when it is a 5023 record. Records of other
/// versions are returned raw and untouched so the caller can upgrade, refuse or keep them;
/// nothing in this crate rewrites them.
#[derive(Clone, Debug)]
pub enum Versioned<T> {
    Current(T),
    /// Older or missing DataVersion (`data_version: None` when missing).
    NeedsUpgrade {
        data_version: Option<i32>,
        raw: Compound,
    },
    Newer {
        data_version: i32,
        raw: Compound,
    },
}
impl<T> Versioned<T> {
    /// Classify `raw` and convert current records with `f`.
    pub fn classify(raw: Compound, f: impl FnOnce(Compound) -> Result<T>) -> Result<Self> {
        Ok(match version_status(&raw) {
            VersionStatus::Current => Versioned::Current(f(raw)?),
            VersionStatus::Older(v) => Versioned::NeedsUpgrade { data_version: Some(v), raw },
            VersionStatus::Missing => Versioned::NeedsUpgrade { data_version: None, raw },
            VersionStatus::Newer(v) => Versioned::Newer { data_version: v, raw },
        })
    }
    pub fn current(self) -> Option<T> {
        match self {
            Versioned::Current(v) => Some(v),
            _ => None,
        }
    }
    /// The legacy strict behaviour: anything but a current record is `Error::Version`.
    pub fn into_result(self) -> Result<T> {
        match self {
            Versioned::Current(v) => Ok(v),
            Versioned::NeedsUpgrade { data_version: Some(v), .. } | Versioned::Newer { data_version: v, .. } => Err(Error::Version(v)),
            Versioned::NeedsUpgrade { data_version: None, .. } => Err(invalid("missing DataVersion")),
        }
    }
}

fn nbt_error(e: mc_nbt::NbtError) -> Error {
    match e {
        mc_nbt::NbtError::TooDeep(n) => Error::TooLarge(format!("NBT nesting deeper than {n}")),
        mc_nbt::NbtError::TooLarge(n) => Error::TooLarge(format!("NBT exceeds accounted quota of {n} bytes")),
        e => Error::Nbt(e),
    }
}

pub(crate) fn decode_nbt_with(bytes: &[u8], limits: &Limits, allow_trailing: bool) -> Result<Compound> {
    let (_, tag, used) = mc_nbt::read_named(bytes, mc_nbt::ReadLimits { max_depth: limits.max_depth, max_bytes: limits.max_accounted })
        .map_err(nbt_error)?;
    // vanilla NbtIo.read stops at the end of the root tag; trailing bytes are ignored there.
    if used != bytes.len() && !allow_trailing {
        return Err(invalid("trailing NBT bytes"));
    }
    match tag {
        Tag::Compound(c) => Ok(c),
        _ => Err(invalid("NBT root is not compound")),
    }
}

/// Strict decode (no trailing bytes) with the default [`Limits`] (depth 512).
pub fn decode_nbt(bytes: &[u8]) -> Result<Compound> {
    decode_nbt_with(bytes, &Limits::default(), false)
}
pub fn encode_nbt(c: &Compound) -> Vec<u8> {
    // = write_named("", Tag::Compound(c)) without cloning the compound: root header, then each
    // entry as a named tag, then TAG_End
    let mut bytes = Vec::with_capacity(16 * 1024);
    bytes.extend_from_slice(&[10, 0, 0]);
    for (k, v) in c {
        mc_nbt::write_named(&mut bytes, k, v);
    }
    bytes.push(0);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    fn nested(depth: usize) -> Compound {
        let mut c = Compound::new();
        for _ in 1..depth {
            let mut o = Compound::new();
            o.insert("n".into(), Tag::Compound(c));
            c = o;
        }
        c
    }
    #[test]
    fn encode_nbt_matches_write_named() {
        let mut c = nested(4);
        c.insert("a".into(), Tag::Int(7));
        c.insert("ü".into(), Tag::String("x".into()));
        c.insert("l".into(), Tag::LongArray(vec![1, -2, 3]));
        let mut want = Vec::new();
        mc_nbt::write_named(&mut want, "", &Tag::Compound(c.clone()));
        assert_eq!(encode_nbt(&c), want);
        let mut e = Vec::new();
        mc_nbt::write_named(&mut e, "", &Tag::Compound(Compound::new()));
        assert_eq!(encode_nbt(&Compound::new()), e);
    }
    /// Review m4: vanilla's depth limit is 512; deeper data is a distinct `TooLarge` error.
    #[test]
    fn depth_512_on_a_default_stack() {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                let ok = encode_nbt(&nested(512));
                assert_eq!(decode_nbt(&ok).unwrap(), nested(512));
                let deep = encode_nbt(&nested(514));
                assert!(matches!(decode_nbt(&deep), Err(Error::TooLarge(_))));
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
