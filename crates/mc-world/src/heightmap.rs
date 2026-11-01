use crate::palette::PalettedContainer;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HeightmapType {
    WorldSurfaceWg,
    WorldSurface,
    OceanFloorWg,
    OceanFloor,
    MotionBlocking,
    MotionBlockingNoLeaves,
}

impl HeightmapType {
    pub const ALL: [HeightmapType; 6] = [
        HeightmapType::WorldSurfaceWg,
        HeightmapType::WorldSurface,
        HeightmapType::OceanFloorWg,
        HeightmapType::OceanFloor,
        HeightmapType::MotionBlocking,
        HeightmapType::MotionBlockingNoLeaves,
    ];
    /// NBT key (vanilla `Heightmap.Types.getSerializationKey`).
    pub fn key(self) -> &'static str {
        match self {
            HeightmapType::WorldSurfaceWg => "WORLD_SURFACE_WG",
            HeightmapType::WorldSurface => "WORLD_SURFACE",
            HeightmapType::OceanFloorWg => "OCEAN_FLOOR_WG",
            HeightmapType::OceanFloor => "OCEAN_FLOOR",
            HeightmapType::MotionBlocking => "MOTION_BLOCKING",
            HeightmapType::MotionBlockingNoLeaves => "MOTION_BLOCKING_NO_LEAVES",
        }
    }
    /// Network id (ordinal of `Heightmap.Types`).
    pub fn network_id(self) -> i32 {
        self as i32
    }
    pub fn from_key(k: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.key() == k)
    }
}

/// 16x16 column heights, stored as `height - min_y` like vanilla (value = first free y above).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heightmap {
    pub kind: HeightmapType,
    /// index = x + z * 16; value relative to min_y (0 = no blocks).
    pub heights: [u16; 256],
}

impl Heightmap {
    pub fn new(kind: HeightmapType) -> Self {
        Heightmap {
            kind,
            heights: [0; 256],
        }
    }
    #[inline]
    pub fn get_relative(&self, x: usize, z: usize) -> u16 {
        self.heights[x + z * 16]
    }
    #[inline]
    pub fn set_relative(&mut self, x: usize, z: usize, v: u16) {
        self.heights[x + z * 16] = v;
    }
    /// Bits per entry: ceil(log2(height + 1)), as vanilla.
    pub fn bits_for_height(world_height: u32) -> u8 {
        let n = world_height as usize + 1;
        (usize::BITS - (n - 1).leading_zeros()) as u8
    }
    /// Packed long array (SimpleBitStorage layout) used both on disk and on the network.
    pub fn to_longs(&self, world_height: u32) -> Vec<i64> {
        let bits = Self::bits_for_height(world_height) as usize;
        let per = 64 / bits;
        let mut out = vec![0i64; 256usize.div_ceil(per)];
        for (i, &h) in self.heights.iter().enumerate() {
            out[i / per] |= ((h as u64) << ((i % per) * bits)) as i64;
        }
        out
    }
    pub fn from_longs(kind: HeightmapType, data: &[i64], world_height: u32) -> Option<Self> {
        let bits = Self::bits_for_height(world_height) as usize;
        let per = 64 / bits;
        if data.len() != 256usize.div_ceil(per) {
            return None;
        }
        let mut hm = Heightmap::new(kind);
        for i in 0..256 {
            hm.heights[i] =
                ((data[i / per] as u64 >> ((i % per) * bits)) & ((1 << bits) - 1)) as u16;
        }
        Some(hm)
    }
}

// Keep the palette import used (heightmaps share the packing rules of SimpleBitStorage).
#[allow(dead_code)]
type _Packing = PalettedContainer<4>;
