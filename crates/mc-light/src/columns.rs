//! Column container: a slab with a hash index and a one-entry lookup cache (most accesses of
//! the propagation loops hit the column of the previous access).

use std::cell::Cell;

use crate::hash::Map;

const NONE: u32 = u32::MAX;

#[derive(Clone, Debug)]
pub(crate) struct Columns<C> {
    index: Map<i64, u32>,
    slab: Vec<(i64, C)>,
    /// `(key, slot)`; slot `NONE` = known to be absent.
    cache: Cell<Option<(i64, u32)>>,
}

impl<C> Default for Columns<C> {
    fn default() -> Self {
        Columns { index: Map::default(), slab: Vec::new(), cache: Cell::new(None) }
    }
}

impl<C> Columns<C> {
    #[inline]
    fn slot(&self, key: i64) -> u32 {
        if let Some((k, s)) = self.cache.get()
            && k == key
        {
            return s;
        }
        let s = self.index.get(&key).copied().unwrap_or(NONE);
        self.cache.set(Some((key, s)));
        s
    }
    #[inline]
    pub fn get(&self, key: i64) -> Option<&C> {
        match self.slot(key) {
            NONE => None,
            s => Some(&self.slab[s as usize].1),
        }
    }
    #[inline]
    pub fn get_mut(&mut self, key: i64) -> Option<&mut C> {
        match self.slot(key) {
            NONE => None,
            s => Some(&mut self.slab[s as usize].1),
        }
    }
    pub fn get_or_insert_with(&mut self, key: i64, f: impl FnOnce() -> C) -> &mut C {
        let s = match self.slot(key) {
            NONE => {
                let s = self.slab.len() as u32;
                self.slab.push((key, f()));
                self.index.insert(key, s);
                self.cache.set(Some((key, s)));
                s
            }
            s => s,
        };
        &mut self.slab[s as usize].1
    }
    pub fn insert(&mut self, key: i64, c: C) {
        match self.slot(key) {
            NONE => {
                self.get_or_insert_with(key, || c);
            }
            s => self.slab[s as usize].1 = c,
        }
    }
    pub fn remove(&mut self, key: i64) -> Option<C> {
        let s = self.index.remove(&key)? as usize;
        let (_, c) = self.slab.swap_remove(s);
        if s < self.slab.len() {
            let moved = self.slab[s].0;
            self.index.insert(moved, s as u32);
        }
        self.cache.set(None);
        Some(c)
    }
    pub fn len(&self) -> usize {
        self.slab.len()
    }
    /// Every column (diagnostics).
    pub fn values(&self) -> impl Iterator<Item = &C> + '_ {
        self.slab.iter().map(|(_, c)| c)
    }
    /// Remove and return every column.
    pub fn drain(&mut self) -> impl Iterator<Item = (i64, C)> + '_ {
        self.index.clear();
        self.cache.set(None);
        self.slab.drain(..)
    }
}
