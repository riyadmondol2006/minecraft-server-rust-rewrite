//! Per-level entity storage (vanilla `PersistentEntitySectionManager` + `EntitySectionStorage`
//! + `EntityTickList` + `EntityLookup`).
//!
//! Invariants:
//! * every stored entity is reachable by handle, network id and UUID, and is listed in exactly
//!   one section (the section of its block position; vanilla `SectionPos.of(blockPosition)`);
//! * tick order is insertion order (vanilla `Int2ObjectLinkedOpenHashMap`); entities added
//!   while ticking are not ticked until the next tick (vanilla iterates a snapshot);
//! * an entity taken out for its tick (`take`) is absent from lookups until `put_back`.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use std::collections::HashMap;

use mc_world::ChunkPos;
use uuid::Uuid;

use super::Entity;
use crate::physics::{Aabb, floor};

/// Generational handle (stable while the entity is stored).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Handle {
    index: u32,
    generation: u32,
}

struct Slot {
    generation: u32,
    entity: Option<Box<Entity>>,
    /// Still registered (id/uuid/section/tick order) while `entity` is taken for ticking.
    live: bool,
    section: i64,
    id: i32,
}

/// vanilla SectionPos.asLong
pub fn section_key(x: i32, y: i32, z: i32) -> i64 {
    ((x as i64 & 0x3F_FFFF) << 42) | ((z as i64 & 0x3F_FFFF) << 20) | (y as i64 & 0xF_FFFF)
}

fn key_parts(k: i64) -> (i32, i32, i32) {
    let x = (k >> 42) as i32;
    let y = ((k << 44) >> 44) as i32;
    let z = ((k << 22) >> 42) as i32;
    (x, y, z)
}

fn section_of(e: &Entity) -> i64 {
    let p = e.base.pos;
    section_key(floor(p.x) >> 4, floor(p.y) >> 4, floor(p.z) >> 4)
}

#[derive(Default)]
pub struct EntityStore {
    slots: Vec<Slot>,
    free: Vec<u32>,
    by_id: HashMap<i32, Handle>,
    by_uuid: HashMap<Uuid, Handle>,
    sections: HashMap<i64, Vec<Handle>>,
    /// Insertion-ordered tick list (tombstones are skipped and compacted).
    tick_list: Vec<Handle>,
    tick_tombstones: usize,
}

impl EntityStore {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn len(&self) -> usize {
        self.by_id.len()
    }
    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    /// Store an entity (vanilla addEntity / addFreshEntity bookkeeping). Returns `None` if an
    /// entity with the same UUID already exists (vanilla refuses duplicates).
    pub fn add(&mut self, e: Entity) -> Option<Handle> {
        if self.by_uuid.contains_key(&e.base.uuid) {
            tracing::warn!("UUID of added entity already exists: {:?}", e);
            return None;
        }
        let section = section_of(&e);
        let id = e.base.id;
        let uuid = e.base.uuid;
        let h = match self.free.pop() {
            Some(i) => {
                let s = &mut self.slots[i as usize];
                s.generation = s.generation.wrapping_add(1);
                s.entity = Some(Box::new(e));
                s.live = true;
                s.section = section;
                s.id = id;
                Handle { index: i, generation: s.generation }
            }
            None => {
                self.slots.push(Slot { generation: 0, entity: Some(Box::new(e)), live: true, section, id });
                Handle { index: self.slots.len() as u32 - 1, generation: 0 }
            }
        };
        self.by_id.insert(id, h);
        self.by_uuid.insert(uuid, h);
        self.sections.entry(section).or_default().push(h);
        self.tick_list.push(h);
        Some(h)
    }

    fn slot(&self, h: Handle) -> Option<&Slot> {
        self.slots.get(h.index as usize).filter(|s| s.generation == h.generation && s.live)
    }
    fn slot_mut(&mut self, h: Handle) -> Option<&mut Slot> {
        self.slots.get_mut(h.index as usize).filter(|s| s.generation == h.generation && s.live)
    }
    pub fn get(&self, h: Handle) -> Option<&Entity> {
        self.slot(h)?.entity.as_deref()
    }
    pub fn get_mut(&mut self, h: Handle) -> Option<&mut Entity> {
        self.slot_mut(h)?.entity.as_deref_mut()
    }
    pub fn handle_of_id(&self, id: i32) -> Option<Handle> {
        self.by_id.get(&id).copied()
    }
    pub fn handle_of_uuid(&self, id: &Uuid) -> Option<Handle> {
        self.by_uuid.get(id).copied()
    }
    pub fn contains_id(&self, id: i32) -> bool {
        self.by_id.contains_key(&id)
    }

    /// Take an entity out for its tick (stays registered).
    pub fn take(&mut self, h: Handle) -> Option<Box<Entity>> {
        self.slot_mut(h)?.entity.take()
    }
    /// Return a taken entity and re-index its section if it moved.
    pub fn put_back(&mut self, h: Handle, e: Box<Entity>) {
        let new_section = section_of(&e);
        let Some(s) = self.slot_mut(h) else { return };
        s.entity = Some(e);
        if s.section != new_section {
            let old = std::mem::replace(&mut s.section, new_section);
            self.move_section(h, old, new_section);
        }
    }
    /// Re-index an entity after its position was changed through `get_mut`.
    pub fn update_section(&mut self, h: Handle) {
        let Some(s) = self.slot(h) else { return };
        let Some(e) = s.entity.as_deref() else { return };
        let new_section = section_of(e);
        if s.section != new_section {
            let old = s.section;
            if let Some(s) = self.slot_mut(h) {
                s.section = new_section;
            }
            self.move_section(h, old, new_section);
        }
    }
    fn move_section(&mut self, h: Handle, old: i64, new: i64) {
        if let Some(v) = self.sections.get_mut(&old) {
            v.retain(|x| *x != h);
            if v.is_empty() {
                self.sections.remove(&old);
            }
        }
        self.sections.entry(new).or_default().push(h);
    }

    /// Unregister and return an entity (also works for a taken entity: returns `None` then and
    /// the caller drops its own box).
    pub fn remove(&mut self, h: Handle) -> Option<Box<Entity>> {
        let s = self.slots.get_mut(h.index as usize).filter(|s| s.generation == h.generation && s.live)?;
        s.live = false;
        let e = s.entity.take();
        let (section, id) = (s.section, s.id);
        self.free.push(h.index);
        self.by_id.remove(&id);
        if let Some(e) = &e {
            self.by_uuid.remove(&e.base.uuid);
        } else {
            self.by_uuid.retain(|_, v| *v != h);
        }
        if let Some(v) = self.sections.get_mut(&section) {
            v.retain(|x| *x != h);
            if v.is_empty() {
                self.sections.remove(&section);
            }
        }
        self.tick_tombstones += 1;
        if self.tick_tombstones > 64 && self.tick_tombstones * 2 > self.tick_list.len() {
            let slots = &self.slots;
            self.tick_list.retain(|x| slots.get(x.index as usize).is_some_and(|s| s.generation == x.generation && s.live));
            self.tick_tombstones = 0;
        }
        e
    }

    /// Snapshot of the tick order (vanilla EntityTickList iteration).
    pub fn tick_snapshot(&self) -> Vec<Handle> {
        self.tick_list.iter().copied().filter(|h| self.slot(*h).is_some()).collect()
    }

    /// Handles of the entities whose section is in chunk `cp` (any y).
    pub fn in_chunk(&self, cp: ChunkPos) -> Vec<Handle> {
        let mut keys: Vec<i64> = self
            .sections
            .keys()
            .copied()
            .filter(|k| {
                let (x, _, z) = key_parts(*k);
                x == cp.x && z == cp.z
            })
            .collect();
        keys.sort_unstable();
        keys.into_iter().flat_map(|k| self.sections[&k].iter().copied()).collect()
    }

    /// vanilla EntitySectionStorage.getEntities(bb): sections overlapping `bb` grown by 2 blocks,
    /// in vanilla iteration order (x, then the section key order of z and y), entities whose
    /// bounding box intersects `bb`. Taken (ticking) entities are skipped.
    pub fn query(&self, bb: &Aabb, mut f: impl FnMut(Handle, &Entity) -> bool) {
        let x0 = floor(bb.min[0] - 2.0) >> 4;
        let x1 = floor(bb.max[0] + 2.0) >> 4;
        let y0 = floor(bb.min[1] - 4.0) >> 4;
        let y1 = floor(bb.max[1] + 0.0) >> 4;
        let z0 = floor(bb.min[2] - 2.0) >> 4;
        let z1 = floor(bb.max[2] + 2.0) >> 4;
        let mut keys = Vec::new();
        for x in x0..=x1 {
            for z in z0..=z1 {
                for y in y0..=y1 {
                    let k = section_key(x, y, z);
                    if self.sections.contains_key(&k) {
                        keys.push(k);
                    }
                }
            }
        }
        keys.sort_unstable_by_key(|k| (key_parts(*k).0, *k & 0x3FF_FFFF_FFFF));
        for k in keys {
            for h in &self.sections[&k] {
                if let Some(e) = self.get(*h)
                    && e.base.bb().intersects(bb)
                    && !f(*h, e)
                {
                    return;
                }
            }
        }
    }

    /// All stored handles in tick order.
    pub fn handles(&self) -> Vec<Handle> {
        self.tick_snapshot()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::types::unknown::UnknownEntity;
    use mc_protocol::types::Vec3;

    fn ent(id: i32, x: f64, y: f64, z: f64) -> Entity {
        let kind = mc_data::EntityKind::from_name("minecraft:item").unwrap();
        Entity::new(kind, id, Vec3::new(x, y, z), Box::new(UnknownEntity))
    }

    #[test]
    fn section_keys_match_vanilla() {
        // SectionPos.asLong(1, -1, -2)
        let k = section_key(1, -1, -2);
        assert_eq!(key_parts(k), (1, -1, -2));
        assert_eq!(k, (1i64 << 42) | ((-2i64 & 0x3F_FFFF) << 20) | 0xF_FFFF);
    }

    #[test]
    fn add_query_move_remove() {
        let mut s = EntityStore::new();
        let a = s.add(ent(1, 0.5, 64.0, 0.5)).unwrap();
        let b = s.add(ent(2, 40.5, 64.0, 0.5)).unwrap();
        assert_eq!(s.len(), 2);
        let mut seen = Vec::new();
        s.query(&Aabb::new(-1.0, 63.0, -1.0, 2.0, 66.0, 2.0), |h, _| {
            seen.push(h);
            true
        });
        assert_eq!(seen, vec![a]);
        // move b next to a through take/put_back
        let mut e = s.take(b).unwrap();
        assert!(s.get(b).is_none(), "taken entities are invisible");
        e.base.pos = Vec3::new(1.0, 64.0, 1.0);
        s.put_back(b, e);
        let mut n = 0;
        s.query(&Aabb::new(-1.0, 63.0, -1.0, 2.0, 66.0, 2.0), |_, _| {
            n += 1;
            true
        });
        assert_eq!(n, 2);
        assert_eq!(s.in_chunk(ChunkPos::new(0, 0)).len(), 2);
        s.remove(a).unwrap();
        assert!(s.get(a).is_none());
        assert_eq!(s.tick_snapshot(), vec![b]);
        // handle reuse bumps the generation
        let c = s.add(ent(3, 0.0, 0.0, 0.0)).unwrap();
        assert_ne!(c, a);
        assert!(s.get(a).is_none());
        assert_eq!(s.handle_of_id(3), Some(c));
    }
}
