/// 2048-byte nibble array for one section of sky or block light (vanilla `DataLayer`).
/// Index = y*256 + z*16 + x; low nibble first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LightNibbles(pub Box<[u8; 2048]>);

impl LightNibbles {
    pub fn new(fill: u8) -> Self {
        let b = (fill & 15) | ((fill & 15) << 4);
        LightNibbles(Box::new([b; 2048]))
    }
    #[inline]
    pub fn get(&self, x: usize, y: usize, z: usize) -> u8 {
        let i = (y << 8) | (z << 4) | x;
        (self.0[i >> 1] >> ((i & 1) * 4)) & 15
    }
    #[inline]
    pub fn set(&mut self, x: usize, y: usize, z: usize, v: u8) {
        let i = (y << 8) | (z << 4) | x;
        let shift = (i & 1) * 4;
        let b = &mut self.0[i >> 1];
        *b = (*b & !(15 << shift)) | ((v & 15) << shift);
    }
    pub fn is_uniform(&self, v: u8) -> bool {
        let b = (v & 15) | ((v & 15) << 4);
        self.0.iter().all(|&x| x == b)
    }
}
