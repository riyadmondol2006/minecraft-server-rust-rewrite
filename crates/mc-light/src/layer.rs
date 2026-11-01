//! vanilla: `net.minecraft.world.level.chunk.DataLayer` — a 16³ nibble array that may be
//! "unmaterialized" (no array, every value = a default). The distinction is observable: vanilla
//! saves and sends a layer unless it is unmaterialized with default 0 (`isEmpty`).

/// Bytes in a materialized layer.
pub const LAYER_BYTES: usize = 2048;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataLayer {
    data: Option<Box<[u8; LAYER_BYTES]>>,
    default: u8,
}

impl Default for DataLayer {
    fn default() -> Self {
        Self::new()
    }
}

impl DataLayer {
    /// `new DataLayer()`: unmaterialized, all 0.
    pub const fn new() -> Self {
        DataLayer { data: None, default: 0 }
    }
    /// `new DataLayer(value)`: unmaterialized, all `value`.
    pub const fn filled(value: u8) -> Self {
        DataLayer { data: None, default: value & 15 }
    }
    /// `new DataLayer(bytes)`: materialized (index y*256+z*16+x, low nibble first).
    pub fn from_bytes(bytes: Box<[u8; LAYER_BYTES]>) -> Self {
        DataLayer { data: Some(bytes), default: 0 }
    }
    /// Copy from a slice; `None` unless it is exactly 2048 bytes.
    pub fn from_slice(bytes: &[u8]) -> Option<Self> {
        let arr: [u8; LAYER_BYTES] = bytes.try_into().ok()?;
        Some(Self::from_bytes(Box::new(arr)))
    }
    #[inline]
    pub fn index(x: usize, y: usize, z: usize) -> usize {
        (y << 8) | (z << 4) | x
    }
    #[inline]
    pub fn get_index(&self, i: usize) -> u8 {
        match &self.data {
            None => self.default,
            Some(d) => (d[i >> 1] >> ((i & 1) << 2)) & 15,
        }
    }
    #[inline]
    pub fn get(&self, x: usize, y: usize, z: usize) -> u8 {
        self.get_index(Self::index(x, y, z))
    }
    #[inline]
    pub fn set_index(&mut self, i: usize, v: u8) {
        let d = self.data_mut();
        let shift = (i & 1) << 2;
        let b = &mut d[i >> 1];
        *b = (*b & !(15 << shift)) | ((v & 15) << shift);
    }
    #[inline]
    pub fn set(&mut self, x: usize, y: usize, z: usize, v: u8) {
        self.set_index(Self::index(x, y, z), v)
    }
    /// `fill(value)`: drops the array.
    pub fn fill(&mut self, value: u8) {
        self.default = value & 15;
        self.data = None;
    }
    /// `getData()`: materializes the array (filled with the default).
    pub fn data_mut(&mut self) -> &mut [u8; LAYER_BYTES] {
        let default = self.default;
        self.data.get_or_insert_with(|| {
            let packed = default | (default << 4);
            Box::new([packed; LAYER_BYTES])
        })
    }
    /// The bytes vanilla would save/send (materializing a copy if needed).
    pub fn to_bytes(&self) -> Box<[u8; LAYER_BYTES]> {
        match &self.data {
            Some(d) => d.clone(),
            None => Box::new([self.default | (self.default << 4); LAYER_BYTES]),
        }
    }
    /// The materialized array, if any.
    pub fn raw(&self) -> Option<&[u8; LAYER_BYTES]> {
        self.data.as_deref()
    }
    /// `isEmpty()`: unmaterialized with default 0 (vanilla neither saves nor sends it).
    pub fn is_empty(&self) -> bool {
        self.data.is_none() && self.default == 0
    }
    /// `isDefinitelyHomogenous()`.
    pub fn is_definitely_homogenous(&self) -> bool {
        self.data.is_none()
    }
    /// `isDefinitelyFilledWith(value)`.
    pub fn is_definitely_filled_with(&self, value: u8) -> bool {
        self.data.is_none() && self.default == value
    }
    /// vanilla `SkyLightSectionStorage.repeatFirstLayer`: the y=0 layer repeated 16 times.
    pub fn repeat_first_layer(&self) -> DataLayer {
        match &self.data {
            None => self.clone(),
            Some(d) => {
                let mut out = Box::new([0u8; LAYER_BYTES]);
                for chunk in out.as_chunks_mut::<128>().0 {
                    chunk.copy_from_slice(&d[..128]);
                }
                DataLayer::from_bytes(out)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nibbles_and_materialization() {
        let mut l = DataLayer::filled(15);
        assert!(!l.is_empty() && l.is_definitely_filled_with(15));
        assert_eq!(l.get(3, 4, 5), 15);
        l.set(3, 4, 5, 7);
        assert_eq!(l.get(3, 4, 5), 7);
        assert_eq!(l.get(2, 4, 5), 15);
        assert!(l.raw().is_some());
        let mut e = DataLayer::new();
        assert!(e.is_empty());
        e.set(0, 0, 0, 0);
        assert!(!e.is_empty(), "setting materializes even with 0");
        // index layout: y*256 + z*16 + x, low nibble first
        let mut m = DataLayer::new();
        m.set(1, 0, 0, 9);
        assert_eq!(m.raw().unwrap()[0], 0x90);
        let r = m.repeat_first_layer();
        assert_eq!(r.get(1, 15, 0), 9);
    }
}
