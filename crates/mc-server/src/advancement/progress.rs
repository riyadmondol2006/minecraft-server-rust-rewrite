//! Player advancement progress (vanilla `PlayerAdvancements`, `AdvancementProgress`,
//! `AdvancementVisibilityEvaluator`, `SimpleCriterionTrigger.trigger`, `AdvancementRewards.grant`):
//! `world/advancements/<uuid>.json` in vanilla's format, the `UpdateAdvancements` packets
//! (flushed once per tick like `ServerPlayer.doTick`), chat announcements, rewards.
//!
//! OWNERSHIP: agent C.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use mc_protocol::Component;
use parking_lot::Mutex;
use uuid::Uuid;

use super::tree::{Criterion, Manager, Spec};
use crate::game::ctx::Ctx;

/// One advancement's criteria (name → obtained time, epoch millis).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub criteria: BTreeMap<String, Option<i64>>,
}

impl Progress {
    fn for_adv(a: &super::tree::Advancement) -> Progress {
        Progress { criteria: a.requirements.iter().flatten().map(|c| (c.clone(), None)).collect() }
    }
    /// vanilla `AdvancementProgress.isDone` (`requirements.test`; empty → not done)
    pub fn is_done(&self, req: &[Vec<String>]) -> bool {
        !req.is_empty() && req.iter().all(|g| g.iter().any(|c| self.criteria.get(c).is_some_and(|v| v.is_some())))
    }
    pub fn has_progress(&self) -> bool {
        self.criteria.values().any(|v| v.is_some())
    }
}

#[derive(Default)]
pub struct PlayerAdvancements {
    pub progress: HashMap<String, Progress>,
    visible: HashSet<String>,
    progress_changed: BTreeSet<String>,
    roots_to_update: BTreeSet<String>,
    first_packet: bool,
    dirty: bool,
    /// inventory slots that changed since the last flush (inventory_changed trigger)
    pending_inventory: Vec<crate::item::ItemStack>,
}

static STORE: Mutex<Option<HashMap<Uuid, PlayerAdvancements>>> = Mutex::new(None);

fn file(id: &Uuid) -> Option<std::path::PathBuf> {
    Some(super::world_dir()?.join("advancements").join(format!("{id}.json")))
}

fn manager() -> Arc<crate::item::resources::Resources> {
    crate::item::resources::get()
}

/// vanilla `DateTimeFormatter("yyyy-MM-dd HH:mm:ss Z")`
fn format_time(ms: i64) -> String {
    let t = chrono::DateTime::from_timestamp_millis(ms).unwrap_or_default();
    t.format("%Y-%m-%d %H:%M:%S %z").to_string()
}

fn parse_time(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S %z").ok().map(|t| t.timestamp_millis())
}

fn load_file(id: &Uuid) -> PlayerAdvancements {
    let mut pa = PlayerAdvancements { first_packet: true, ..Default::default() };
    let Some(p) = file(id).filter(|p| p.exists()) else { return pa };
    let v: serde_json::Value =
        match std::fs::read(&p).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string())) {
            Ok(v) => v,
            Err(e) => {
                tracing::error!("Couldn't parse player advancements in {}: {e}", p.display());
                return pa;
            }
        };
    let res = manager();
    let m = &res.advancements;
    if let Some(o) = v.as_object() {
        for (k, e) in o {
            if k == "DataVersion" {
                continue;
            }
            let id = mc_registry::qualified(k);
            let Some(i) = m.get(&id) else {
                tracing::warn!("Ignored advancement '{id}' in progress file {} - it doesn't exist anymore?", p.display());
                continue;
            };
            let mut prog = Progress::for_adv(&m.list[i]);
            if let Some(cs) = e.get("criteria").and_then(|c| c.as_object()) {
                for (c, t) in cs {
                    // vanilla: unknown criteria are kept in the map (and saved back)
                    prog.criteria.insert(c.clone(), t.as_str().and_then(parse_time));
                }
            }
            pa.progress.insert(id, prog);
        }
    }
    pa
}

/// Run `f` on a player's advancements (loaded on first use).
fn with<R>(id: &Uuid, f: impl FnOnce(&mut PlayerAdvancements) -> R) -> R {
    let mut g = STORE.lock();
    let m = g.get_or_insert_with(HashMap::new);
    f(m.entry(*id).or_insert_with(|| load_file(id)))
}

/// vanilla `PlayerAdvancements.save`
pub fn save(id: &Uuid) {
    let Some(p) = file(id) else { return };
    let json = {
        let mut g = STORE.lock();
        let Some(pa) = g.as_mut().and_then(|m| m.get_mut(id)) else { return };
        if !pa.dirty {
            return;
        }
        pa.dirty = false;
        let mut out = serde_json::Map::new();
        let mut keys: Vec<&String> = pa.progress.keys().collect();
        keys.sort();
        let res = manager();
        for k in keys {
            let prog = &pa.progress[k];
            if !prog.has_progress() {
                continue;
            }
            let mut crit = serde_json::Map::new();
            for (c, t) in &prog.criteria {
                if let Some(t) = t {
                    crit.insert(c.clone(), serde_json::Value::String(format_time(*t)));
                }
            }
            let done = res.advancements.get(k).is_some_and(|i| prog.is_done(&res.advancements.list[i].requirements));
            out.insert(k.clone(), serde_json::json!({"criteria": crit, "done": done}));
        }
        out.insert("DataVersion".into(), serde_json::Value::from(mc_data::WORLD_VERSION));
        serde_json::Value::Object(out)
    };
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = p.with_extension("json.tmp");
    let r = std::fs::write(&tmp, serde_json::to_vec_pretty(&json).unwrap_or_default()).and_then(|_| std::fs::rename(&tmp, &p));
    if let Err(e) = r {
        tracing::error!("Couldn't save player advancements to {}: {e}", p.display());
    }
}

/// Save and forget (logout).
pub fn unload(id: &Uuid) {
    save(id);
    if let Some(m) = STORE.lock().as_mut() {
        m.remove(id);
    }
}

/// The progress of advancement `adv` for a player (vanilla `getOrStartProgress`).
pub fn progress_of(id: &Uuid, adv: &str) -> Option<Progress> {
    with(id, |pa| pa.progress.get(adv).cloned())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// vanilla `PlayerAdvancements.award(holder, criterion)`; returns whether it changed.
pub fn award(ctx: &mut Ctx, player: usize, adv: usize, criterion: &str) -> bool {
    let res = manager();
    let m = &res.advancements;
    let a = m.list[adv].clone();
    let uuid = ctx.players[player].profile.id;
    let (changed, newly_done, was_done) = with(&uuid, |pa| {
        let prog = pa.progress.entry(a.id.clone()).or_insert_with(|| Progress::for_adv(&a));
        let was_done = prog.is_done(&a.requirements);
        let mut changed = false;
        if let Some(v) = prog.criteria.get_mut(criterion)
            && v.is_none()
        {
            *v = Some(now_ms());
            changed = true;
        }
        let done = prog.is_done(&a.requirements);
        if changed {
            pa.progress_changed.insert(a.id.clone());
            pa.dirty = true;
        }
        if !was_done && done {
            pa.roots_to_update.insert(m.list[m.root(adv)].id.clone());
        }
        (changed, !was_done && done, was_done)
    });
    let _ = was_done;
    if changed && newly_done {
        grant_rewards(ctx, player, &a.rewards);
        if let Some(d) = &a.display
            && d.announce_to_chat
            && ctx.rule_bool("minecraft:show_advancement_messages")
        {
            // vanilla AdvancementType.createAnnouncement
            let kind = ["task", "challenge", "goal"][d.frame.clamp(0, 2) as usize];
            let color = if d.frame == 1 { "dark_purple" } else { "green" };
            let name = Component::translatable("chat.square_brackets", vec![d.title.clone()]).color(color);
            let who = crate::combat::player_display_name(&ctx.players[player]);
            let msg = Component::translatable(format!("chat.type.advancement.{kind}"), vec![who, name]);
            for p in ctx.players.iter() {
                p.system_message(msg.clone());
            }
            tracing::info!("{}", msg.to_plain());
        }
    }
    changed
}

/// vanilla `PlayerAdvancements.revoke`
pub fn revoke(ctx: &mut Ctx, player: usize, adv: usize, criterion: &str) -> bool {
    let res = manager();
    let m = &res.advancements;
    let a = m.list[adv].clone();
    let uuid = ctx.players[player].profile.id;
    with(&uuid, |pa| {
        let prog = pa.progress.entry(a.id.clone()).or_insert_with(|| Progress::for_adv(&a));
        let was_done = prog.is_done(&a.requirements);
        let mut changed = false;
        if let Some(v) = prog.criteria.get_mut(criterion)
            && v.is_some()
        {
            *v = None;
            changed = true;
        }
        if changed {
            pa.progress_changed.insert(a.id.clone());
            pa.dirty = true;
        }
        if was_done && !prog.is_done(&a.requirements) {
            pa.roots_to_update.insert(m.list[m.root(adv)].id.clone());
        }
        changed
    })
}

/// vanilla `AdvancementRewards.grant`
fn grant_rewards(ctx: &mut Ctx, player: usize, r: &super::tree::Rewards) {
    if r.experience != 0 {
        ctx.players[player].give_experience_points(r.experience);
    }
    let res = manager();
    let mut changed = false;
    for table in &r.loot {
        let Some(t) = res.loot.tables.get(table).cloned() else { continue };
        let params = crate::loot::LootParams {
            origin: Some(ctx.players[player].pos),
            this_entity: Some(Arc::new(crate::loot::world::player_snapshot(&ctx.players[player], &ctx.level.name))),
            ..Default::default()
        };
        for s in crate::loot::world::run_table(ctx, &t, &params, 0) {
            let mut s = s;
            if crate::menu::inventory::add(&mut ctx.players[player], &mut s) && s.is_empty() {
                let r = &mut ctx.players[player].random;
                let pitch = ((r.next_float() - r.next_float()) * 0.7 + 1.0) * 2.0;
                let at = ctx.players[player].pos;
                ctx.play_sound(None, at, "minecraft:entity.item.pickup", crate::game::ctx::sound_source::PLAYERS, 0.2, pitch);
                changed = true;
            } else if !s.is_empty() {
                crate::entity::types::item::drop_from_player(ctx, player, s, false, false);
            }
        }
    }
    if changed {
        crate::game::inventory::send_all(&mut ctx.players[player]);
    }
    if !r.recipes.is_empty() {
        super::recipe_book::award_recipes(ctx, player, &r.recipes);
    }
    if let Some(f) = &r.function {
        tracing::warn!("unimplemented: advancement reward function {f} (data-pack functions are not run yet)");
    }
}

/// vanilla `SimpleCriterionTrigger.trigger(player, matcher)`: every unobtained criterion of an
/// unfinished advancement with this trigger whose conditions match (and the player predicate).
pub fn trigger(ctx: &mut Ctx, player: usize, kind: &str, matcher: impl Fn(&mut Ctx, &Criterion) -> bool) {
    let res = manager();
    let m = &res.advancements;
    let Some(list) = m.listeners.get(kind) else { return };
    let uuid = ctx.players[player].profile.id;
    let open: Vec<(usize, String)> = with(&uuid, |pa| {
        list.iter()
            .filter(|(adv, c)| {
                let a = &m.list[*adv];
                match pa.progress.get(&a.id) {
                    Some(p) => !p.is_done(&a.requirements) && p.criteria.get(c).is_some_and(|v| v.is_none()),
                    None => !a.requirements.is_empty(),
                }
            })
            .cloned()
            .collect()
    });
    if open.is_empty() {
        return;
    }
    let mut player_params: Option<crate::loot::LootParams> = None;
    let mut matched = Vec::new();
    for (adv, name) in open {
        let Some((_, c)) = m.list[adv].criteria.iter().find(|(n, _)| *n == name) else { continue };
        if matches!(c.spec, Spec::Unsupported | Spec::Impossible) || !matcher(ctx, c) {
            continue;
        }
        if let Some(h) = &c.player {
            let params = player_params.get_or_insert_with(|| crate::loot::LootParams {
                origin: Some(ctx.players[player].pos),
                this_entity: Some(Arc::new(crate::loot::world::player_snapshot(&ctx.players[player], &ctx.level.name))),
                ..Default::default()
            });
            let cond = match h {
                crate::loot::Holder::Direct(c) => Some(c.clone()),
                crate::loot::Holder::Ref(id) => res.loot.predicates.get(id).cloned(),
            };
            let params = params.clone();
            if !cond.is_some_and(|c| crate::loot::world::test_condition(ctx, &c, &params)) {
                continue;
            }
        }
        matched.push((adv, name));
    }
    for (adv, name) in matched {
        award(ctx, player, adv, &name);
    }
}

/// Queue a changed player inventory slot (vanilla `ServerPlayer.containerListener.slotChanged`
/// → `INVENTORY_CHANGED`), evaluated by the next [`flush`].
pub fn queue_inventory_change(id: &Uuid, stack: crate::item::ItemStack) {
    let mut g = STORE.lock();
    if let Some(pa) = g.as_mut().and_then(|m| m.get_mut(id)) {
        pa.pending_inventory.push(stack);
    }
}

/// Run the queued `inventory_changed` triggers now (vanilla fires them from the slot listener
/// while the inventory changes, e.g. inside `/give`, so advancement chat lines come first).
pub fn run_inventory_triggers(ctx: &mut Ctx, player: usize) {
    let uuid = ctx.players[player].profile.id;
    let pending = with(&uuid, |pa| std::mem::take(&mut pa.pending_inventory));
    for s in pending {
        super::triggers::inventory_changed(ctx, player, &s);
    }
}

/// vanilla `AdvancementVisibilityEvaluator.evaluateVisibility` for one root.
fn evaluate_visibility(m: &Manager, root: usize, done: &dyn Fn(usize) -> bool, out: &mut Vec<(usize, bool)>) {
    #[derive(Clone, Copy, PartialEq)]
    enum Rule {
        Show,
        Hide,
        NoChange,
    }
    fn rule(m: &Manager, i: usize, is_done: bool) -> Rule {
        match &m.list[i].display {
            None => Rule::Hide,
            Some(_) if is_done => Rule::Show,
            Some(d) if d.hidden => Rule::Hide,
            Some(_) => Rule::NoChange,
        }
    }
    fn walk(m: &Manager, i: usize, stack: &mut Vec<Rule>, done: &dyn Fn(usize) -> bool, out: &mut Vec<(usize, bool)>) -> bool {
        let self_done = done(i);
        stack.push(rule(m, i, self_done));
        let mut any = self_done;
        for &c in &m.children[i] {
            any |= walk(m, c, stack, done, out);
        }
        let visible = any || {
            let mut v = false;
            for k in 0..=2 {
                match stack[stack.len() - 1 - k] {
                    Rule::Show => {
                        v = true;
                        break;
                    }
                    Rule::Hide => break,
                    Rule::NoChange => {}
                }
            }
            v
        };
        stack.pop();
        out.push((i, visible));
        any
    }
    let mut stack = vec![Rule::NoChange; 3];
    walk(m, root, &mut stack, done, out);
}

/// vanilla `PlayerAdvancements.flushDirty` (+ the per-tick `location` trigger every 20 ticks
/// and the pending `inventory_changed` checks).
pub fn flush(ctx: &mut Ctx, player: usize) {
    let uuid = ctx.players[player].profile.id;
    if with(&uuid, |pa| pa.first_packet) {
        on_join(ctx, player);
    }
    let pending = with(&uuid, |pa| std::mem::take(&mut pa.pending_inventory));
    for s in pending {
        super::triggers::inventory_changed(ctx, player, &s);
    }
    if ctx.tick.is_multiple_of(20) {
        trigger(ctx, player, "minecraft:location", |_, _| true);
    }
    trigger(ctx, player, "minecraft:tick", |_, _| true);
    let res = manager();
    let m = &res.advancements;
    let payload = with(&uuid, |pa| {
        if pa.first_packet {
            // vanilla: every root is evaluated for the first packet
            for (i, a) in m.list.iter().enumerate() {
                if m.parent[i].is_none() {
                    pa.roots_to_update.insert(a.id.clone());
                }
            }
        }
        if !(pa.first_packet || !pa.roots_to_update.is_empty() || !pa.progress_changed.is_empty()) {
            return None;
        }
        let mut added: Vec<usize> = Vec::new();
        let mut removed: Vec<String> = Vec::new();
        let roots: Vec<String> = std::mem::take(&mut pa.roots_to_update).into_iter().collect();
        for r in roots {
            let Some(ri) = m.get(&r) else { continue };
            let mut out = Vec::new();
            let progress = &pa.progress;
            let done = |i: usize| progress.get(&m.list[i].id).is_some_and(|p| p.is_done(&m.list[i].requirements));
            evaluate_visibility(m, ri, &done, &mut out);
            for (i, vis) in out {
                let id = &m.list[i].id;
                if vis {
                    if pa.visible.insert(id.clone()) {
                        added.push(i);
                        if pa.progress.contains_key(id) {
                            pa.progress_changed.insert(id.clone());
                        }
                    }
                } else if pa.visible.remove(id) {
                    removed.push(id.clone());
                }
            }
        }
        let changed: Vec<String> = std::mem::take(&mut pa.progress_changed).into_iter().filter(|a| pa.visible.contains(a)).collect();
        let first = pa.first_packet;
        pa.first_packet = false;
        if changed.is_empty() && added.is_empty() && removed.is_empty() {
            return None;
        }
        use mc_protocol::WriteExt;
        let mut w = Vec::new();
        w.put_varint(mc_data::packets::play::clientbound::UPDATE_ADVANCEMENTS);
        w.put_bool(first);
        w.put_varint(added.len() as i32);
        for i in &added {
            super::tree::encode_positioned(m, *i, &mut w);
        }
        w.put_varint(removed.len() as i32);
        for r in &removed {
            w.put_str(r);
        }
        w.put_varint(changed.len() as i32);
        for id in &changed {
            w.put_str(id);
            let p = &pa.progress[id];
            w.put_varint(p.criteria.len() as i32);
            for (c, t) in &p.criteria {
                w.put_str(c);
                match t {
                    Some(t) => {
                        w.put_bool(true);
                        w.put_i64(*t);
                    }
                    None => w.put_bool(false),
                }
            }
        }
        w.put_bool(true);
        Some(w)
    });
    if let Some(w) = payload {
        ctx.players[player].out.send_payload(w);
    }
}

/// vanilla `PlayerAdvancements.checkForAutomaticTriggers` on load: criteria-less advancements.
pub fn on_join(ctx: &mut Ctx, player: usize) {
    let res = manager();
    let m = &res.advancements;
    for (i, a) in m.list.iter().enumerate() {
        if a.criteria.is_empty() {
            award(ctx, player, i, "");
            grant_rewards(ctx, player, &a.rewards);
        }
    }
}

/// `/advancement` helpers: grant/revoke every criterion of `adv`; returns whether anything changed.
pub fn set_all(ctx: &mut Ctx, player: usize, adv: usize, grant: bool) -> bool {
    let res = manager();
    let names: Vec<String> = res.advancements.list[adv].requirements.iter().flatten().cloned().collect();
    let mut any = false;
    for n in names {
        any |= if grant { award(ctx, player, adv, &n) } else { revoke(ctx, player, adv, &n) };
    }
    any
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_format_round_trips() {
        let s = format_time(1_700_000_000_000);
        assert_eq!(s, "2023-11-14 22:13:20 +0000");
        assert_eq!(parse_time(&s), Some(1_700_000_000_000));
    }

    #[test]
    fn vanilla_advancements_load_and_lay_out() {
        let Some(res) = crate::item::resources::install_vanilla_for_tests() else { return };
        let m = &res.advancements;
        let errs: Vec<&String> = res.errors.iter().filter(|e| e.starts_with("advancement")).take(8).collect();
        assert!(m.list.len() > 1000, "{} advancements; errors: {errs:?}", m.list.len());
        let root = m.get("minecraft:story/root").unwrap();
        assert_eq!(m.position[root], (0.0, m.position[root].1));
        let mine = m.get("minecraft:story/mine_stone").unwrap();
        assert_eq!(m.parent[mine], Some(root));
        assert_eq!(m.position[mine].0, 1.0);
        let p = Progress::for_adv(&m.list[root]);
        assert!(!p.is_done(&m.list[root].requirements));
    }
}

#[cfg(test)]
mod wire_tests {
    use super::*;

    /// The first `UpdateAdvancements` body of a player without progress, for
    /// `tools/oracle-c/run.sh decode-advancements run/gameplay-c/advancements.bin out.json`.
    #[test]
    #[ignore]
    fn advancements_write_payload() {
        let res = crate::item::resources::install_vanilla_for_tests().expect("vanilla data");
        let m = &res.advancements;
        // visibility of a player without progress (vanilla: nothing until the first grant)
        let mut visible = 0;
        for r in (0..m.list.len()).filter(|&i| m.parent[i].is_none()) {
            let mut out = Vec::new();
            evaluate_visibility(m, r, &|_| false, &mut out);
            visible += out.iter().filter(|(_, v)| *v).count();
        }
        eprintln!("{visible} visible for a new player");
        // encode every advancement to check the wire format
        let added: Vec<usize> = (0..m.list.len()).collect();
        use mc_protocol::WriteExt;
        let mut w = Vec::new();
        w.put_bool(true);
        w.put_varint(added.len() as i32);
        for i in &added {
            super::super::tree::encode_positioned(m, *i, &mut w);
        }
        w.put_varint(0);
        w.put_varint(0);
        w.put_bool(true);
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/gameplay-c");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("advancements.bin"), w).unwrap();
        eprintln!("{} advancements encoded", added.len());
    }
}
