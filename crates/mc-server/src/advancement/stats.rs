//! Statistics (vanilla `ServerStatsCounter`, `Stats`): `world/stats/<uuid>.json` as
//! `{"stats": {"<type>": {"<id>": n}}, "DataVersion": 5023}`.
//!
//! OWNERSHIP: agent C.

use std::collections::{BTreeMap, HashMap};

use parking_lot::Mutex;
use uuid::Uuid;

use crate::game::ctx::Ctx;
use crate::item::ItemStack;

#[derive(Debug, Default, Clone)]
pub struct StatsCounter {
    /// stat type (`minecraft:custom`, `minecraft:crafted`, …) → id → value
    pub stats: BTreeMap<String, BTreeMap<String, i32>>,
    pub dirty: bool,
    /// changed since the last `AwardStats` (vanilla `dirty` set for sendStats)
    pub pending: BTreeMap<String, BTreeMap<String, i32>>,
}

impl StatsCounter {
    pub fn get(&self, ty: &str, id: &str) -> i32 {
        self.stats.get(ty).and_then(|m| m.get(id)).copied().unwrap_or(0)
    }
    /// vanilla `StatsCounter.increment` (saturating add like `Math.min(…, MAX)` via setValue)
    pub fn increment(&mut self, ty: &str, id: &str, by: i32) {
        let v = (self.get(ty, id) as i64 + by as i64).clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        self.set(ty, id, v);
    }
    pub fn set(&mut self, ty: &str, id: &str, v: i32) {
        self.stats.entry(ty.to_owned()).or_default().insert(id.to_owned(), v);
        self.pending.entry(ty.to_owned()).or_default().insert(id.to_owned(), v);
        self.dirty = true;
    }
    pub fn to_json(&self) -> serde_json::Value {
        let mut stats = serde_json::Map::new();
        for (ty, m) in &self.stats {
            let inner: serde_json::Map<String, serde_json::Value> =
                m.iter().map(|(k, v)| (k.clone(), serde_json::Value::from(*v))).collect();
            stats.insert(ty.clone(), serde_json::Value::Object(inner));
        }
        serde_json::json!({"stats": stats, "DataVersion": mc_data::WORLD_VERSION})
    }
    pub fn from_json(v: &serde_json::Value) -> StatsCounter {
        let mut c = StatsCounter::default();
        if let Some(s) = v.get("stats").and_then(|s| s.as_object()) {
            for (ty, m) in s {
                if let Some(m) = m.as_object() {
                    for (id, n) in m {
                        if let Some(n) = n.as_i64() {
                            c.stats.entry(mc_registry::qualified(ty)).or_default().insert(mc_registry::qualified(id), n as i32);
                        }
                    }
                }
            }
        }
        c
    }
}

static STORE: Mutex<Option<HashMap<Uuid, StatsCounter>>> = Mutex::new(None);

fn file(id: &Uuid) -> Option<std::path::PathBuf> {
    Some(super::world_dir()?.join("stats").join(format!("{id}.json")))
}

/// Run `f` on the player's counter (loaded from disk on first use).
pub fn with<R>(id: &Uuid, f: impl FnOnce(&mut StatsCounter) -> R) -> R {
    let mut g = STORE.lock();
    let m = g.get_or_insert_with(HashMap::new);
    let c = m.entry(*id).or_insert_with(|| {
        file(id)
            .filter(|p| p.exists())
            .and_then(|p| {
                match std::fs::read(&p).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string())) {
                    Ok(v) => Some(StatsCounter::from_json(&v)),
                    Err(e) => {
                        tracing::error!("could not read {}: {e}", p.display());
                        None
                    }
                }
            })
            .unwrap_or_default()
    });
    f(c)
}

/// Save one player's stats (vanilla `ServerStatsCounter.save`).
pub fn save(id: &Uuid) {
    let Some(p) = file(id) else { return };
    let json = {
        let mut g = STORE.lock();
        let Some(c) = g.as_mut().and_then(|m| m.get_mut(id)) else { return };
        if !c.dirty {
            return;
        }
        c.dirty = false;
        c.to_json()
    };
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = p.with_extension("json.tmp");
    let r = std::fs::write(&tmp, serde_json::to_vec(&json).unwrap_or_default()).and_then(|_| std::fs::rename(&tmp, &p));
    if let Err(e) = r {
        tracing::error!("could not save {}: {e}", p.display());
    }
}

/// Forget a player's counter after saving (logout).
pub fn unload(id: &Uuid) {
    save(id);
    if let Some(m) = STORE.lock().as_mut() {
        m.remove(id);
    }
}

/// vanilla `Player.awardStat(type, id, amount)`
pub fn award(ctx: &mut Ctx, player: usize, ty: &str, id: &str, amount: i32) {
    let uuid = ctx.players[player].profile.id;
    with(&uuid, |c| c.increment(ty, id, amount));
}

/// `Stats.CUSTOM` stat (`minecraft:interact_with_crafting_table`, …)
pub fn award_custom(ctx: &mut Ctx, player: usize, id: &str, amount: i32) {
    award(ctx, player, "minecraft:custom", id, amount);
}

/// vanilla `ItemStack.onCraftedBy(player, count)`: `Stats.ITEM_CRAFTED` + the item's
/// `onCraftedBy` hook (no 26.3 item overrides it with server-visible effects except
/// `MapItem`/`ComplexItem`, not modelled).
pub fn award_crafted(ctx: &mut Ctx, player: usize, item: &ItemStack, count: i32) {
    if item.is_empty() {
        return;
    }
    award(ctx, player, "minecraft:crafted", item.item_name(), count);
}
