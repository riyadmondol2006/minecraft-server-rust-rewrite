//! Block and block-state identifiers.
//!
//! [`BlockState`] is the global palette id used on the wire and in chunk palettes.
//! [`Block`] is the `minecraft:block` registry protocol id.
//! State ids are laid out as a mixed-radix number over the block's properties
//! (in [`BlockInfo::properties`] order, last property varying fastest), exactly as vanilla.

use std::collections::HashMap;
use std::fmt;
use std::sync::OnceLock;

use crate::generated::blocks::{BLOCKS, PROPERTIES, STATE_COUNT, STATE_TO_BLOCK};

pub struct PropertyDef {
    pub name: &'static str,
    pub values: &'static [&'static str],
}

pub struct BlockInfo {
    pub name: &'static str,
    /// Block definition type from the report (e.g. `minecraft:stair`); empty if absent.
    pub kind: &'static str,
    pub first_state: u16,
    pub state_count: u16,
    pub default_state: u16,
    /// Indexes into [`PROPERTIES`], in state-id ordering.
    pub properties: &'static [u16],
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
#[repr(transparent)]
pub struct BlockState(pub u16);

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(transparent)]
pub struct Block(pub u16);

impl Block {
    #[inline]
    pub fn info(self) -> &'static BlockInfo {
        &BLOCKS[self.0 as usize]
    }
    #[inline]
    pub fn name(self) -> &'static str {
        self.info().name
    }
    #[inline]
    pub fn default_state(self) -> BlockState {
        BlockState(self.info().default_state)
    }
    #[inline]
    pub fn first_state(self) -> BlockState {
        BlockState(self.info().first_state)
    }
    pub fn states(self) -> impl Iterator<Item = BlockState> {
        let i = self.info();
        (i.first_state..i.first_state + i.state_count).map(BlockState)
    }
    pub fn properties(self) -> impl Iterator<Item = &'static PropertyDef> {
        self.info()
            .properties
            .iter()
            .map(|&p| &PROPERTIES[p as usize])
    }
    /// Look up a block by name (`minecraft:stone` or `stone`).
    pub fn from_name(name: &str) -> Option<Block> {
        static MAP: OnceLock<HashMap<&'static str, u16>> = OnceLock::new();
        let map = MAP.get_or_init(|| {
            BLOCKS
                .iter()
                .enumerate()
                .map(|(i, b)| (b.name, i as u16))
                .collect()
        });
        let key = name.strip_prefix("minecraft:").unwrap_or(name);
        // All vanilla blocks are namespaced `minecraft:`.
        map.get(format!("minecraft:{key}").as_str())
            .map(|&i| Block(i))
    }
    pub const COUNT: usize = crate::generated::blocks::BLOCK_COUNT;
}

impl BlockState {
    pub const AIR: BlockState = BlockState(0);
    pub const COUNT: usize = STATE_COUNT;

    #[inline]
    pub fn id(self) -> u16 {
        self.0
    }
    #[inline]
    pub fn from_id(id: u32) -> Option<BlockState> {
        ((id as usize) < STATE_COUNT).then_some(BlockState(id as u16))
    }
    #[inline]
    pub fn block(self) -> Block {
        Block(STATE_TO_BLOCK[self.0 as usize])
    }
    #[inline]
    pub fn is_default(self) -> bool {
        self.block().info().default_state == self.0
    }
    /// True for `air`, `cave_air` and `void_air`.
    #[inline]
    pub fn is_air(self) -> bool {
        static AIRS: OnceLock<[u16; 3]> = OnceLock::new();
        let a = AIRS.get_or_init(|| {
            ["air", "cave_air", "void_air"].map(|n| Block::from_name(n).unwrap().info().first_state)
        });
        a.contains(&self.0)
    }

    /// True if this state carries a non-empty fluid state (water/lava source or flowing,
    /// bubble columns, kelp, seagrass, or `waterlogged=true`).
    ///
    /// NOTE: derived from block names/properties; to be replaced by the exact table emitted by
    /// `tools/java-extractor` (`FluidState.isEmpty()` per state).
    pub fn has_fluid(self) -> bool {
        static FLUID: OnceLock<Vec<bool>> = OnceLock::new();
        FLUID.get_or_init(|| {
            (0..STATE_COUNT as u16)
                .map(|id| {
                    let s = BlockState(id);
                    let n = s.block().name();
                    matches!(
                        n,
                        "minecraft:water"
                            | "minecraft:lava"
                            | "minecraft:bubble_column"
                            | "minecraft:kelp"
                            | "minecraft:kelp_plant"
                            | "minecraft:seagrass"
                            | "minecraft:tall_seagrass"
                    ) || s.get("waterlogged") == Some("true")
                })
                .collect()
        })[self.0 as usize]
    }

    /// Value index of each property, in [`BlockInfo::properties`] order.
    fn decompose(self) -> impl Iterator<Item = (&'static PropertyDef, usize)> {
        let info = self.block().info();
        let mut rem = (self.0 - info.first_state) as usize;
        let mut out: [(u16, usize); 8] = [(0, 0); 8];
        let n = info.properties.len();
        for (i, &p) in info.properties.iter().enumerate().rev() {
            let len = PROPERTIES[p as usize].values.len();
            out[i] = (p, rem % len);
            rem /= len;
        }
        out.into_iter()
            .take(n)
            .map(|(p, v)| (&PROPERTIES[p as usize], v))
    }

    /// Value of property `name`, e.g. `state.get("facing") == Some("north")`.
    pub fn get(self, name: &str) -> Option<&'static str> {
        self.decompose()
            .find(|(p, _)| p.name == name)
            .map(|(p, v)| p.values[v])
    }

    /// All property (name, value) pairs in state ordering.
    pub fn properties(self) -> impl Iterator<Item = (&'static str, &'static str)> {
        self.decompose().map(|(p, v)| (p.name, p.values[v]))
    }

    /// Return this state with property `name` set to `value`; `None` if invalid.
    pub fn with(self, name: &str, value: &str) -> Option<BlockState> {
        let info = self.block().info();
        let mut stride = 1usize;
        let rel = (self.0 - info.first_state) as usize;
        for &p in info.properties.iter().rev() {
            let def = &PROPERTIES[p as usize];
            let len = def.values.len();
            if def.name == name {
                let cur = (rel / stride) % len;
                let new = def.values.iter().position(|v| *v == value)?;
                let rel2 = rel - cur * stride + new * stride;
                return Some(BlockState(info.first_state + rel2 as u16));
            }
            stride *= len;
        }
        None
    }

    /// Build a state from a block and a list of property values. Unspecified properties take the
    /// block's default values. Returns `None` for unknown properties or values.
    pub fn from_properties<'a>(
        block: Block,
        props: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Option<BlockState> {
        let mut s = block.default_state();
        for (k, v) in props {
            s = s.with(k, v)?;
        }
        Some(s)
    }

    /// Parse `minecraft:oak_stairs[facing=east,half=top]` (namespace optional).
    pub fn parse(s: &str) -> Option<BlockState> {
        let (name, props) = match s.find('[') {
            Some(i) => (&s[..i], s[i + 1..].strip_suffix(']')?),
            None => (s, ""),
        };
        let block = Block::from_name(name.trim())?;
        let iter = props
            .split(',')
            .filter(|p| !p.trim().is_empty())
            .map(|kv| kv.split_once('=').map(|(k, v)| (k.trim(), v.trim())));
        let mut state = block.default_state();
        for kv in iter {
            let (k, v) = kv?;
            state = state.with(k, v)?;
        }
        Some(state)
    }
}

impl fmt::Display for BlockState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.block().name())?;
        let mut first = true;
        for (k, v) in self.properties() {
            f.write_str(if first { "[" } else { "," })?;
            first = false;
            write!(f, "{k}={v}")?;
        }
        if !first {
            f.write_str("]")?;
        }
        Ok(())
    }
}

impl fmt::Debug for BlockState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BlockState({} = {})", self.0, self)
    }
}

impl fmt::Debug for Block {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Block({})", self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basics() {
        assert!(BlockState::AIR.is_air());
        assert_eq!(BlockState::AIR.block().name(), "minecraft:air");
        let stone = Block::from_name("stone").unwrap();
        assert_eq!(stone.default_state().0, 1);
    }

    #[test]
    fn stairs_roundtrip() {
        let s = BlockState::parse("minecraft:oak_stairs[facing=east,half=bottom,waterlogged=true]")
            .unwrap();
        assert_eq!(s.get("facing"), Some("east"));
        assert_eq!(s.get("half"), Some("bottom"));
        assert_eq!(s.get("shape"), Some("straight"));
        assert_eq!(BlockState::parse(&s.to_string()), Some(s));
        // Matches blocks.json: oak_stairs first state 5463 = facing=north,half=top,shape=straight,waterlogged=true
        let first = Block::from_name("oak_stairs").unwrap().first_state();
        assert_eq!(first.0, 5463);
        assert_eq!(first.get("waterlogged"), Some("true"));
    }

    #[test]
    fn every_state_roundtrips() {
        for id in 0..BlockState::COUNT as u16 {
            let s = BlockState(id);
            assert_eq!(BlockState::parse(&s.to_string()), Some(s), "{s}");
        }
    }
}
