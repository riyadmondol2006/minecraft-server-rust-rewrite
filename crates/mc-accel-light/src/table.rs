//! Light properties of the server's block states, computed by the server itself (vanilla code
//! plus whatever mods changed), so modded and modified states propagate exactly like on the
//! Java path.
//!
//! Per state id: `props = dampening | emission << 4 | isEmptyShape << 8 | useShape << 9` and six
//! face ids (`LightEngine.getOcclusionShape(state, dir)` interned by the server, id 0 = empty).
//! `occludes[a * faces + b]` = `Shapes.faceShapeOccludes(face a, face b)`.

use std::sync::Mutex;

use mc_light::props::{LightTable, StateLight};

use crate::{Error, Result};

struct Cached {
    props: Vec<i32>,
    faces: Vec<i32>,
    occludes: Vec<u8>,
    table: &'static LightTable,
}

/// Build (or reuse an identical, already built) table. Tables are leaked: one per distinct
/// registry per process (a dedicated server builds one).
pub fn build(props: &[i32], faces: &[i32], occludes: &[u8], face_count: usize) -> Result<&'static LightTable> {
    static CACHE: Mutex<Vec<Cached>> = Mutex::new(Vec::new());
    let mut cache = CACHE.lock().map_err(|_| Error::new("table cache poisoned"))?;
    if let Some(c) = cache.iter().find(|c| c.props == props && c.faces == faces && c.occludes == occludes) {
        return Ok(c.table);
    }
    if faces.len() != props.len().checked_mul(6).ok_or_else(|| Error::new("table size"))? {
        return Err(Error::new(format!("{} face ids for {} states", faces.len(), props.len())));
    }
    if face_count.checked_mul(face_count) != Some(occludes.len()) {
        return Err(Error::new(format!("{} occlusion entries for {face_count} faces", occludes.len())));
    }
    let mut states = Vec::with_capacity(props.len());
    for (i, &p) in props.iter().enumerate() {
        if p & !0x3FF != 0 {
            return Err(Error::new(format!("invalid light properties {p:#x} of state {i}")));
        }
        let mut f = [0u16; 6];
        for (slot, &v) in f.iter_mut().zip(&faces[i * 6..i * 6 + 6]) {
            *slot = u16::try_from(v).map_err(|_| Error::new(format!("face id {v}")))?;
        }
        states.push(StateLight::new((p & 15) as u8, ((p >> 4) & 15) as u8, p & 0x100 != 0, p & 0x200 != 0, f));
    }
    let table = LightTable::from_parts(states, face_count, occludes.iter().map(|&b| b != 0).collect()).map_err(Error::new)?;
    let table: &'static LightTable = Box::leak(Box::new(table));
    cache.push(Cached { props: props.to_vec(), faces: faces.to_vec(), occludes: occludes.to_vec(), table });
    Ok(table)
}
