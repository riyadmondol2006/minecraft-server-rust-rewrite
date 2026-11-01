//! Fast block-state property access for hot paths (redstone, fluids): vanilla
//! `BlockState.getValue/setValue/hasProperty` without string decomposition.
//!
//! A [`Prop`] is a property *name*; on first use it builds, for every block state, the index of
//! the property's value (255 = the block has no such property) and, per block, the stride of
//! the property in the state id (mc-data lays states out as a mixed-radix number, last property
//! fastest, exactly like vanilla's `StateDefinition`). Lookups are then one table read and
//! updates one multiply-add.
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use std::sync::OnceLock;

use mc_data::{Block, BlockState};
use mc_protocol::types::Direction;

const ABSENT: u8 = 255;

struct Table {
    /// value index per state id
    idx: Box<[u8]>,
    /// per block id: stride of the property, number of values, integer value of index 0
    /// (integer properties are consecutive), direction ordinal per value index (255 = not a
    /// direction), the value names
    stride: Box<[u16]>,
    int_base: Box<[i16]>,
    values: Box<[&'static [&'static str]]>,
    dirs: Box<[[u8; 6]]>,
}

/// A block-state property by name (`"power"`, `"facing"`, `"waterlogged"`, ...).
pub struct Prop {
    name: &'static str,
    table: OnceLock<Table>,
}

fn dir_ordinal(v: &str) -> u8 {
    match v {
        "down" => 0,
        "up" => 1,
        "north" => 2,
        "south" => 3,
        "west" => 4,
        "east" => 5,
        _ => ABSENT,
    }
}

/// vanilla Direction ordinal → `Direction`.
#[inline]
pub fn dir_from_ordinal(o: u8) -> Direction {
    match o {
        0 => Direction::Down,
        1 => Direction::Up,
        2 => Direction::North,
        3 => Direction::South,
        4 => Direction::West,
        _ => Direction::East,
    }
}

impl Prop {
    pub const fn new(name: &'static str) -> Prop {
        Prop { name, table: OnceLock::new() }
    }

    fn t(&self) -> &Table {
        self.table.get_or_init(|| {
            let mut idx = vec![ABSENT; BlockState::COUNT].into_boxed_slice();
            let n = Block::COUNT;
            let mut stride = vec![0u16; n].into_boxed_slice();
            let mut int_base = vec![0i16; n].into_boxed_slice();
            let mut values: Box<[&'static [&'static str]]> = vec![&[][..]; n].into_boxed_slice();
            let mut dirs = vec![[ABSENT; 6]; n].into_boxed_slice();
            for b in 0..n {
                let block = Block(b as u16);
                let props: Vec<&'static mc_data::PropertyDef> = block.properties().collect();
                let Some(pi) = props.iter().position(|p| p.name == self.name) else { continue };
                let s: usize = props[pi + 1..].iter().map(|p| p.values.len()).product();
                let len = props[pi].values.len();
                stride[b] = s as u16;
                values[b] = props[pi].values;
                int_base[b] = props[pi].values[0].parse::<i16>().unwrap_or(0);
                for (k, v) in props[pi].values.iter().enumerate().take(6) {
                    dirs[b][k] = dir_ordinal(v);
                }
                let first = block.first_state().0 as usize;
                for st in block.states() {
                    let rel = st.0 as usize - first;
                    idx[st.0 as usize] = ((rel / s) % len) as u8;
                }
            }
            Table { idx, stride, int_base, values, dirs }
        })
    }

    /// Value index of the property in `s` (`None` if the block does not have it).
    #[inline]
    pub fn idx(&self, s: BlockState) -> Option<u8> {
        let i = self.t().idx[s.0 as usize];
        (i != ABSENT).then_some(i)
    }
    /// vanilla `hasProperty`
    #[inline]
    pub fn has(&self, s: BlockState) -> bool {
        self.t().idx[s.0 as usize] != ABSENT
    }
    /// Integer property value (`power`, `level`, `age`, `delay`, ...); 0 when absent.
    #[inline]
    pub fn int(&self, s: BlockState) -> i32 {
        let t = self.t();
        let i = t.idx[s.0 as usize];
        if i == ABSENT { 0 } else { t.int_base[s.block().0 as usize] as i32 + i as i32 }
    }
    /// Integer property value or `None` when absent.
    #[inline]
    pub fn get_int(&self, s: BlockState) -> Option<i32> {
        self.has(s).then(|| self.int(s))
    }
    /// Boolean property value (`false` when absent). mc-data orders boolean values `true, false`.
    #[inline]
    pub fn bool(&self, s: BlockState) -> bool {
        self.t().idx[s.0 as usize] == 0
    }
    /// The value name (`"north"`, `"top"`, ...).
    #[inline]
    pub fn str(&self, s: BlockState) -> Option<&'static str> {
        let t = self.t();
        let i = t.idx[s.0 as usize];
        (i != ABSENT).then(|| t.values[s.block().0 as usize][i as usize])
    }
    /// Direction-valued property (`facing`, `horizontal_facing`, ...).
    #[inline]
    pub fn dir(&self, s: BlockState) -> Option<Direction> {
        let t = self.t();
        let i = t.idx[s.0 as usize];
        if i == ABSENT || i >= 6 {
            return None;
        }
        let o = t.dirs[s.block().0 as usize][i as usize];
        (o != ABSENT).then(|| dir_from_ordinal(o))
    }

    #[inline]
    fn with_idx(&self, s: BlockState, new: u8) -> BlockState {
        let t = self.t();
        let cur = t.idx[s.0 as usize];
        if cur == ABSENT {
            return s;
        }
        let b = s.block().0 as usize;
        if new as usize >= t.values[b].len() {
            return s;
        }
        let stride = t.stride[b] as i32;
        BlockState((s.0 as i32 + (new as i32 - cur as i32) * stride) as u16)
    }
    /// `setValue` for an integer property; unchanged if absent or out of range.
    #[inline]
    pub fn with_int(&self, s: BlockState, v: i32) -> BlockState {
        let t = self.t();
        if t.idx[s.0 as usize] == ABSENT {
            return s;
        }
        let i = v - t.int_base[s.block().0 as usize] as i32;
        if !(0..255).contains(&i) {
            return s;
        }
        self.with_idx(s, i as u8)
    }
    #[inline]
    pub fn with_bool(&self, s: BlockState, v: bool) -> BlockState {
        self.with_idx(s, if v { 0 } else { 1 })
    }
    pub fn with_str(&self, s: BlockState, v: &str) -> BlockState {
        let t = self.t();
        if t.idx[s.0 as usize] == ABSENT {
            return s;
        }
        match t.values[s.block().0 as usize].iter().position(|x| *x == v) {
            Some(i) => self.with_idx(s, i as u8),
            None => s,
        }
    }
    pub fn with_dir(&self, s: BlockState, d: Direction) -> BlockState {
        let t = self.t();
        if t.idx[s.0 as usize] == ABSENT {
            return s;
        }
        let o = d as u8;
        match t.dirs[s.block().0 as usize].iter().position(|x| *x == o) {
            Some(i) => self.with_idx(s, i as u8),
            None => s,
        }
    }
    /// Number of values (vanilla `getPossibleValues().size()`) for the block of `s`.
    pub fn len(&self, b: Block) -> usize {
        self.t().values[b.0 as usize].len()
    }
    /// Highest integer value of the property for a block (e.g. `CropBlock.getMaxAge`).
    pub fn max_int(&self, b: Block) -> i32 {
        let t = self.t();
        t.int_base[b.0 as usize] as i32 + t.values[b.0 as usize].len() as i32 - 1
    }
}

// The properties used by the redstone / fluid / block code (vanilla `BlockStateProperties`).
pub static POWER: Prop = Prop::new("power");
pub static POWERED: Prop = Prop::new("powered");
pub static LIT: Prop = Prop::new("lit");
pub static FACING: Prop = Prop::new("facing");
pub static AXIS: Prop = Prop::new("axis");
pub static WATERLOGGED: Prop = Prop::new("waterlogged");
pub static LEVEL: Prop = Prop::new("level");
pub static AGE: Prop = Prop::new("age");
pub static DELAY: Prop = Prop::new("delay");
pub static LOCKED: Prop = Prop::new("locked");
pub static MODE: Prop = Prop::new("mode");
pub static EXTENDED: Prop = Prop::new("extended");
pub static TYPE: Prop = Prop::new("type");
pub static SHORT: Prop = Prop::new("short");
pub static FACE: Prop = Prop::new("face");
pub static HALF: Prop = Prop::new("half");
pub static OPEN: Prop = Prop::new("open");
pub static NORTH: Prop = Prop::new("north");
pub static EAST: Prop = Prop::new("east");
pub static SOUTH: Prop = Prop::new("south");
pub static WEST: Prop = Prop::new("west");
pub static UP: Prop = Prop::new("up");
pub static DOWN: Prop = Prop::new("down");
pub static DRAG: Prop = Prop::new("drag");
pub static INVERTED: Prop = Prop::new("inverted");
pub static SHAPE: Prop = Prop::new("shape");
pub static TRIGGERED: Prop = Prop::new("triggered");
pub static ENABLED: Prop = Prop::new("enabled");
pub static NOTE: Prop = Prop::new("note");
pub static INSTRUMENT: Prop = Prop::new("instrument");
pub static UNSTABLE: Prop = Prop::new("unstable");
pub static ATTACHED: Prop = Prop::new("attached");
pub static DISARMED: Prop = Prop::new("disarmed");
pub static DISTANCE: Prop = Prop::new("distance");
pub static PERSISTENT: Prop = Prop::new("persistent");
pub static MOISTURE: Prop = Prop::new("moisture");
pub static STAGE: Prop = Prop::new("stage");
pub static LAYERS: Prop = Prop::new("layers");
pub static SNOWY: Prop = Prop::new("snowy");
pub static HINGE: Prop = Prop::new("hinge");
pub static IN_WALL: Prop = Prop::new("in_wall");
pub static OCCUPIED: Prop = Prop::new("occupied");
pub static PART: Prop = Prop::new("part");
pub static BOTTOM: Prop = Prop::new("bottom");
pub static HANGING: Prop = Prop::new("hanging");
pub static CANDLES: Prop = Prop::new("candles");
pub static ORIENTATION: Prop = Prop::new("orientation");
pub static CRAFTING: Prop = Prop::new("crafting");
pub static SCULK_SENSOR_PHASE: Prop = Prop::new("sculk_sensor_phase");
pub static ROTATION: Prop = Prop::new("rotation");
pub static BITES: Prop = Prop::new("bites");
pub static HAS_BOOK: Prop = Prop::new("has_book");
pub static HAS_RECORD: Prop = Prop::new("has_record");
pub static EGGS: Prop = Prop::new("eggs");
pub static HATCH: Prop = Prop::new("hatch");
pub static LEAVES: Prop = Prop::new("leaves");
pub static TILT: Prop = Prop::new("tilt");
pub static SIGNAL_FIRE: Prop = Prop::new("signal_fire");
pub static EYE: Prop = Prop::new("eye");
pub static CHARGES: Prop = Prop::new("charges");
pub static BERRIES: Prop = Prop::new("berries");
pub static PICKLES: Prop = Prop::new("pickles");
pub static CONDITIONAL: Prop = Prop::new("conditional");
pub static FLOWER_AMOUNT: Prop = Prop::new("flower_amount");
pub static SEGMENT_AMOUNT: Prop = Prop::new("segment_amount");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_mc_data_accessors() {
        // every state of a few property-rich blocks: table lookups == string lookups
        for name in ["redstone_wire", "repeater", "comparator", "water", "oak_stairs", "piston", "observer", "note_block"] {
            let b = Block::from_name(name).unwrap();
            for s in b.states() {
                for (k, v) in s.properties() {
                    let p = Prop::new(k);
                    assert_eq!(p.str(s), Some(v), "{s} {k}");
                    if let Ok(i) = v.parse::<i32>() {
                        assert_eq!(p.int(s), i);
                        assert_eq!(p.with_int(s, i), s);
                    }
                    for other in b.properties().find(|d| d.name == k).unwrap().values {
                        assert_eq!(p.with_str(s, other), s.with(k, other).unwrap(), "{s} {k}={other}");
                    }
                }
            }
        }
        let wire = Block::from_name("redstone_wire").unwrap().default_state();
        assert_eq!(POWER.int(wire), 0);
        assert_eq!(POWER.int(POWER.with_int(wire, 15)), 15);
        assert_eq!(POWER.with_int(wire, 16), wire, "out of range is ignored");
        let rep = BlockState::parse("repeater[delay=3,facing=west]").unwrap();
        assert_eq!(DELAY.int(rep), 3);
        assert_eq!(FACING.dir(rep), Some(Direction::West));
        assert_eq!(FACING.dir(FACING.with_dir(rep, Direction::South)), Some(Direction::South));
        assert!(!POWERED.bool(rep));
        assert!(POWERED.bool(POWERED.with_bool(rep, true)));
        assert!(!POWER.has(rep));
        assert_eq!(POWER.with_int(rep, 3), rep);
    }
}
