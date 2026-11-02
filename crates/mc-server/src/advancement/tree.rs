//! Advancements as loaded from data packs (vanilla `Advancement`, `DisplayInfo`,
//! `AdvancementRewards`, `Criterion`, `AdvancementTree`, `TreeNodePosition`) and their network
//! form (`ClientboundUpdateAdvancementsPacket.PositionedAdvancement`).
//!
//! Criteria are parsed into [`Spec`] for the triggers mcrs fires; other trigger types are kept as
//! [`Spec::Unsupported`] (never granted; listed once at load).
//!
//! OWNERSHIP: agent C.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use mc_protocol::Component;
use serde_json::Value;

use crate::loot::Holder;
use crate::loot::condition::Condition;
use crate::predicate::{Ints, ItemPredicate, PResult, Tags, obj};

#[derive(Clone, Debug)]
pub struct Display {
    pub title: Component,
    pub description: Component,
    pub icon: crate::recipe::Template,
    /// vanilla AdvancementType id (task 0, challenge 1, goal 2)
    pub frame: i32,
    pub show_toast: bool,
    pub announce_to_chat: bool,
    pub hidden: bool,
    pub background: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Rewards {
    pub experience: i32,
    pub recipes: Vec<String>,
    pub loot: Vec<String>,
    pub function: Option<String>,
}

/// Trigger-specific conditions of a criterion.
#[derive(Clone, Debug)]
pub enum Spec {
    /// `inventory_changed`
    InventoryChanged {
        items: Vec<ItemPredicate>,
        occupied: Ints,
        full: Ints,
        empty: Ints,
    },
    /// `recipe_unlocked` (`recipes`: one id or a list)
    RecipeUnlocked(Vec<String>),
    /// `recipe_crafted` / `crafter_recipe_crafted`
    RecipeCrafted {
        recipes: Vec<String>,
        ingredients: Vec<ItemPredicate>,
    },
    /// `consume_item`, `filled_bucket`, `used_totem`, `using_item`, `shot_crossbow`,
    /// `item_durability_changed` (item only)
    Item(Option<ItemPredicate>),
    /// `enchanted_item`
    EnchantedItem {
        item: Option<ItemPredicate>,
        levels: Ints,
    },
    /// `brewed_potion`
    BrewedPotion(Option<String>),
    /// `construct_beacon`
    ConstructBeacon(Ints),
    /// `changed_dimension`
    ChangedDimension {
        from: Option<String>,
        to: Option<String>,
    },
    /// `player_killed_entity` / `entity_killed_player` (entity condition only; killing_blow kept raw)
    Killed {
        entity: Option<Holder<Condition>>,
        killing_blow: Option<Value>,
    },
    /// `villager_trade` (`TradeTrigger`: villager entity conditions + result item predicate)
    Trade {
        villager: Option<Holder<Condition>>,
        item: Option<ItemPredicate>,
    },
    /// `placed_block` / `item_used_on_block` (location conditions)
    ItemUsedOnLocation(Option<Holder<Condition>>),
    /// `location`, `tick`, `slept_in_bed`, `hero_of_the_village`, `avoid_vibration` (player only)
    Player,
    /// `impossible`
    Impossible,
    Unsupported,
}

#[derive(Clone, Debug)]
pub struct Criterion {
    pub trigger: String,
    pub player: Option<Holder<Condition>>,
    pub spec: Spec,
}

#[derive(Clone, Debug)]
pub struct Advancement {
    pub id: String,
    pub parent: Option<String>,
    pub display: Option<Display>,
    pub rewards: Rewards,
    /// criteria in the JSON's order
    pub criteria: Vec<(String, Criterion)>,
    pub requirements: Vec<Vec<String>>,
    pub sends_telemetry: bool,
}

/// `ContextAwarePredicate` holder: an inline condition, a list (all must pass) or a reference.
fn condition_holder(v: &Value, tags: &Tags) -> PResult<Holder<Condition>> {
    match v {
        Value::Array(a) => {
            let terms: PResult<Vec<Holder<Condition>>> =
                a.iter().map(|c| crate::loot::parse_holder(c, |x| Condition::parse(x, tags))).collect();
            Ok(Holder::Direct(Arc::new(Condition::AllOf(terms?))))
        }
        _ => crate::loot::parse_holder(v, |x| Condition::parse(x, tags)),
    }
}

fn opt_item(o: &serde_json::Map<String, Value>, k: &str, tags: &Tags) -> PResult<Option<ItemPredicate>> {
    o.get(k).map(|v| ItemPredicate::parse(v, tags)).transpose()
}

/// vanilla `Recipe.LIST_CODEC` (a recipe id or a list of ids)
fn recipe_list(v: Option<&Value>) -> PResult<Vec<String>> {
    match v {
        Some(Value::String(s)) => Ok(vec![mc_registry::qualified(s)]),
        Some(Value::Array(a)) => Ok(a.iter().filter_map(|x| x.as_str().map(mc_registry::qualified)).collect()),
        _ => Err("missing recipes".into()),
    }
}

fn parse_spec(trigger: &str, c: &serde_json::Map<String, Value>, tags: &Tags) -> PResult<Spec> {
    let t = trigger.trim_start_matches("minecraft:");
    Ok(match t {
        "inventory_changed" => {
            let items = match c.get("items") {
                Some(Value::Array(a)) => a.iter().map(|i| ItemPredicate::parse(i, tags)).collect::<PResult<Vec<_>>>()?,
                _ => Vec::new(),
            };
            let slots = c.get("slots").and_then(|s| s.as_object());
            let r = |k: &str| Ints::parse_opt(slots.and_then(|s| s.get(k)));
            Spec::InventoryChanged { items, occupied: r("occupied")?, full: r("full")?, empty: r("empty")? }
        }
        "recipe_unlocked" => Spec::RecipeUnlocked(recipe_list(c.get("recipes"))?),
        "recipe_crafted" | "crafter_recipe_crafted" => {
            let ingredients = match c.get("ingredients") {
                Some(Value::Array(a)) => a.iter().map(|i| ItemPredicate::parse(i, tags)).collect::<PResult<Vec<_>>>()?,
                _ => Vec::new(),
            };
            Spec::RecipeCrafted { recipes: recipe_list(c.get("recipes"))?, ingredients }
        }
        "consume_item" | "filled_bucket" | "used_totem" | "using_item" | "shot_crossbow" => Spec::Item(opt_item(c, "item", tags)?),
        "enchanted_item" => Spec::EnchantedItem { item: opt_item(c, "item", tags)?, levels: Ints::parse_opt(c.get("levels"))? },
        "brewed_potion" => Spec::BrewedPotion(c.get("potion").and_then(|p| p.as_str()).map(mc_registry::qualified)),
        "construct_beacon" => Spec::ConstructBeacon(Ints::parse_opt(c.get("level"))?),
        "changed_dimension" => Spec::ChangedDimension {
            from: c.get("from").and_then(|p| p.as_str()).map(mc_registry::qualified),
            to: c.get("to").and_then(|p| p.as_str()).map(mc_registry::qualified),
        },
        "player_killed_entity" | "entity_killed_player" => Spec::Killed {
            entity: c.get("entity").map(|v| condition_holder(v, tags)).transpose()?,
            killing_blow: c.get("killing_blow").cloned(),
        },
        "villager_trade" => {
            Spec::Trade { villager: c.get("villager").map(|v| condition_holder(v, tags)).transpose()?, item: opt_item(c, "item", tags)? }
        }
        "placed_block" | "item_used_on_block" | "default_block_use" | "any_block_use" => {
            Spec::ItemUsedOnLocation(c.get("location").map(|v| condition_holder(v, tags)).transpose()?)
        }
        "location" | "tick" | "slept_in_bed" | "hero_of_the_village" | "avoid_vibration" => Spec::Player,
        "impossible" => Spec::Impossible,
        _ => Spec::Unsupported,
    })
}

fn component(v: &Value) -> Component {
    Component::from_json(v).unwrap_or_else(|_| Component::text(""))
}

impl Advancement {
    pub fn parse(id: &str, v: &Value, tags: &Tags) -> PResult<Advancement> {
        let o = obj(v)?;
        let mut criteria = Vec::new();
        if let Some(Value::Object(cs)) = o.get("criteria") {
            for (name, cv) in cs {
                let co = obj(cv)?;
                let trigger = mc_registry::qualified(co.get("trigger").and_then(|t| t.as_str()).ok_or("criterion needs trigger")?);
                let empty = serde_json::Map::new();
                let conds = co.get("conditions").and_then(|c| c.as_object()).unwrap_or(&empty);
                let player = conds.get("player").map(|p| condition_holder(p, tags)).transpose()?;
                let spec = parse_spec(&trigger, conds, tags).map_err(|e| format!("criterion {name}: {e}"))?;
                criteria.push((name.clone(), Criterion { trigger, player, spec }));
            }
        }
        // vanilla AdvancementRequirements.allOf(criteria names) when absent
        let requirements = match o.get("requirements") {
            Some(Value::Array(a)) => a
                .iter()
                .map(|g| g.as_array().map(|g| g.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default())
                .collect(),
            _ => criteria.iter().map(|(n, _)| vec![n.clone()]).collect(),
        };
        let display = match o.get("display") {
            Some(d) => {
                let d = obj(d)?;
                let frame = match d.get("frame").and_then(|f| f.as_str()).unwrap_or("task") {
                    "challenge" => 1,
                    "goal" => 2,
                    _ => 0,
                };
                let b = |k: &str, def: bool| d.get(k).and_then(|v| v.as_bool()).unwrap_or(def);
                Some(Display {
                    title: component(d.get("title").ok_or("display needs title")?),
                    description: component(d.get("description").ok_or("display needs description")?),
                    icon: crate::recipe::Template::parse(d.get("icon").ok_or("display needs icon")?)?,
                    frame,
                    show_toast: b("show_toast", true),
                    announce_to_chat: b("announce_to_chat", true),
                    hidden: b("hidden", false),
                    background: d.get("background").and_then(|v| v.as_str()).map(mc_registry::qualified),
                })
            }
            None => None,
        };
        let mut rewards = Rewards::default();
        if let Some(Value::Object(r)) = o.get("rewards") {
            rewards.experience = r.get("experience").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let list = |k: &str| -> Vec<String> {
                r.get(k)
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(mc_registry::qualified)).collect())
                    .unwrap_or_default()
            };
            rewards.recipes = list("recipes");
            rewards.loot = list("loot");
            rewards.function = r.get("function").and_then(|v| v.as_str()).map(mc_registry::qualified);
        }
        Ok(Advancement {
            id: id.to_owned(),
            parent: o.get("parent").and_then(|p| p.as_str()).map(mc_registry::qualified),
            display,
            rewards,
            criteria,
            requirements,
            sends_telemetry: o.get("sends_telemetry_event").and_then(|v| v.as_bool()).unwrap_or(false),
        })
    }
}

/// vanilla `ServerAdvancementManager` + `AdvancementTree` (+ positions).
#[derive(Default)]
pub struct Manager {
    /// insertion (tree) order: parents before children
    pub list: Vec<Arc<Advancement>>,
    pub index: HashMap<String, usize>,
    pub parent: Vec<Option<usize>>,
    pub children: Vec<Vec<usize>>,
    /// (x, y) from `TreeNodePosition.run` (advancements with a display)
    pub position: Vec<(f32, f32)>,
    /// trigger type → (advancement, criterion name)
    pub listeners: HashMap<String, Vec<(usize, String)>>,
}

impl Manager {
    pub fn load(source: &dyn mc_registry::ResourceSource, paths: &[String], tags: &Tags) -> (Manager, Vec<String>) {
        let mut errors = Vec::new();
        let mut parsed: BTreeMap<String, Advancement> = BTreeMap::new();
        for p in paths {
            let Some(rest) = p.strip_prefix("data/") else { continue };
            let Some((ns, rel)) = rest.split_once('/') else { continue };
            let Some(id) = rel.strip_prefix("advancement/").and_then(|r| r.strip_suffix(".json")) else { continue };
            let id = format!("{ns}:{id}");
            let r = source
                .read(p)
                .ok_or_else(|| "unreadable".to_owned())
                .and_then(|b| serde_json::from_slice::<Value>(&b).map_err(|e| e.to_string()))
                .and_then(|v| Advancement::parse(&id, &v, tags));
            match r {
                Ok(a) => {
                    parsed.insert(id, a);
                }
                Err(e) => errors.push(format!("advancement {id}: {e}")),
            }
        }
        // vanilla AdvancementTree.addAll: insert those whose parent is known, repeatedly
        let mut m = Manager::default();
        let mut pending: Vec<Advancement> = parsed.into_values().collect();
        while !pending.is_empty() {
            let before = pending.len();
            let mut rest = Vec::new();
            for a in pending {
                let parent = match &a.parent {
                    Some(p) => match m.index.get(p) {
                        Some(&i) => Some(i),
                        None => {
                            rest.push(a);
                            continue;
                        }
                    },
                    None => None,
                };
                let i = m.list.len();
                m.index.insert(a.id.clone(), i);
                m.parent.push(parent);
                m.children.push(Vec::new());
                if let Some(p) = parent {
                    m.children[p].push(i);
                }
                for (name, c) in &a.criteria {
                    m.listeners.entry(c.trigger.clone()).or_default().push((i, name.clone()));
                }
                m.list.push(Arc::new(a));
            }
            pending = rest;
            if pending.len() == before {
                errors.push(format!("Couldn't load advancements: {:?}", pending.iter().map(|a| a.id.clone()).collect::<Vec<_>>()));
                break;
            }
        }
        m.position = vec![(0.0, 0.0); m.list.len()];
        let roots: Vec<usize> = (0..m.list.len()).filter(|&i| m.parent[i].is_none()).collect();
        for r in roots {
            if m.list[r].display.is_some() {
                layout(&mut m, r);
            }
        }
        let mut unsupported: Vec<&str> = m
            .list
            .iter()
            .flat_map(|a| a.criteria.iter())
            .filter(|(_, c)| matches!(c.spec, Spec::Unsupported))
            .map(|(_, c)| c.trigger.as_str())
            .collect();
        unsupported.sort_unstable();
        unsupported.dedup();
        if !unsupported.is_empty() {
            tracing::info!("unimplemented: advancement triggers {} (criteria using them are never granted)", unsupported.join(", "));
        }
        (m, errors)
    }
    pub fn get(&self, id: &str) -> Option<usize> {
        self.index.get(id).copied()
    }
    /// The root of `i`'s tree.
    pub fn root(&self, mut i: usize) -> usize {
        while let Some(p) = self.parent[i] {
            i = p;
        }
        i
    }
}

// ---- TreeNodePosition ---------------------------------------------------------------------------

struct Pos {
    adv: usize,
    parent: Option<usize>,
    previous_sibling: Option<usize>,
    child_index: i32,
    children: Vec<usize>,
    ancestor: usize,
    thread: Option<usize>,
    x: i32,
    y: f32,
    modv: f32,
    change: f32,
    shift: f32,
}

/// vanilla `TreeNodePosition.run(root)`
fn layout(m: &mut Manager, root: usize) {
    let mut nodes: Vec<Pos> = Vec::new();
    fn build(
        m: &Manager,
        nodes: &mut Vec<Pos>,
        adv: usize,
        parent: Option<usize>,
        prev: Option<usize>,
        child_index: i32,
        depth: i32,
    ) -> usize {
        let me = nodes.len();
        nodes.push(Pos {
            adv,
            parent,
            previous_sibling: prev,
            child_index,
            children: Vec::new(),
            ancestor: me,
            thread: None,
            x: depth,
            y: -1.0,
            modv: 0.0,
            change: 0.0,
            shift: 0.0,
        });
        let mut previous = None;
        for &c in &m.children[adv] {
            previous = add_child(m, nodes, me, c, previous);
        }
        me
    }
    fn add_child(m: &Manager, nodes: &mut Vec<Pos>, me: usize, adv: usize, mut previous: Option<usize>) -> Option<usize> {
        if m.list[adv].display.is_some() {
            let idx = nodes[me].children.len() as i32 + 1;
            let depth = nodes[me].x + 1;
            let n = build(m, nodes, adv, Some(me), previous, idx, depth);
            nodes[me].children.push(n);
            previous = Some(n);
        } else {
            for &g in &m.children[adv] {
                previous = add_child(m, nodes, me, g, previous);
            }
        }
        previous
    }
    let r = build(m, &mut nodes, root, None, None, 1, 0);
    first_walk(&mut nodes, r);
    let ry = nodes[r].y;
    let min = second_walk(&mut nodes, r, 0.0, 0, ry);
    if min < 0.0 {
        third_walk(&mut nodes, r, -min);
    }
    for n in &nodes {
        m.position[n.adv] = (n.x as f32, n.y);
    }
}

fn first_walk(n: &mut Vec<Pos>, v: usize) {
    if n[v].children.is_empty() {
        n[v].y = match n[v].previous_sibling {
            Some(p) => n[p].y + 1.0,
            None => 0.0,
        };
        return;
    }
    let mut default_ancestor: Option<usize> = None;
    for c in n[v].children.clone() {
        first_walk(n, c);
        default_ancestor = Some(apportion(n, c, default_ancestor.unwrap_or(c)));
    }
    execute_shifts(n, v);
    let first = n[v].children[0];
    let last = *n[v].children.last().unwrap();
    let midpoint = (n[first].y + n[last].y) / 2.0;
    match n[v].previous_sibling {
        Some(p) => {
            n[v].y = n[p].y + 1.0;
            n[v].modv = n[v].y - midpoint;
        }
        None => n[v].y = midpoint,
    }
}

fn second_walk(n: &mut Vec<Pos>, v: usize, mod_sum: f32, depth: i32, mut min: f32) -> f32 {
    n[v].y += mod_sum;
    n[v].x = depth;
    if n[v].y < min {
        min = n[v].y;
    }
    let m = n[v].modv;
    for c in n[v].children.clone() {
        min = second_walk(n, c, mod_sum + m, depth + 1, min);
    }
    min
}

fn third_walk(n: &mut Vec<Pos>, v: usize, offset: f32) {
    n[v].y += offset;
    for c in n[v].children.clone() {
        third_walk(n, c, offset);
    }
}

fn execute_shifts(n: &mut [Pos], v: usize) {
    let mut shift = 0.0f32;
    let mut change = 0.0f32;
    for &c in n[v].children.clone().iter().rev() {
        n[c].y += shift;
        n[c].modv += shift;
        change += n[c].change;
        shift += n[c].shift + change;
    }
}

fn previous_or_thread(n: &[Pos], v: usize) -> Option<usize> {
    n[v].thread.or_else(|| n[v].children.first().copied())
}

fn next_or_thread(n: &[Pos], v: usize) -> Option<usize> {
    n[v].thread.or_else(|| n[v].children.last().copied())
}

fn apportion(n: &mut [Pos], this: usize, mut default_ancestor: usize) -> usize {
    let Some(prev) = n[this].previous_sibling else { return default_ancestor };
    let parent = n[this].parent.expect("a sibling has a parent");
    let (mut vir, mut vor, mut vil, mut vol) = (this, this, prev, n[parent].children[0]);
    let (mut sir, mut sor, mut sil, mut sol) = (n[this].modv, n[this].modv, n[vil].modv, n[vol].modv);
    while let (Some(nl), Some(pr)) = (next_or_thread(n, vil), previous_or_thread(n, vir)) {
        vil = nl;
        vir = pr;
        vol = previous_or_thread(n, vol).unwrap_or(vol);
        vor = next_or_thread(n, vor).unwrap_or(vor);
        n[vor].ancestor = this;
        let shift = (n[vil].y + sil) - (n[vir].y + sir) + 1.0;
        if shift > 0.0 {
            let a = get_ancestor(n, vil, this, default_ancestor);
            move_subtree(n, a, this, shift);
            sir += shift;
            sor += shift;
        }
        sil += n[vil].modv;
        sir += n[vir].modv;
        sol += n[vol].modv;
        sor += n[vor].modv;
    }
    if next_or_thread(n, vil).is_some() && next_or_thread(n, vor).is_none() {
        n[vor].thread = next_or_thread(n, vil);
        n[vor].modv += sil - sor;
    } else {
        if previous_or_thread(n, vir).is_some() && previous_or_thread(n, vol).is_none() {
            n[vol].thread = previous_or_thread(n, vir);
            n[vol].modv += sir - sol;
        }
        default_ancestor = this;
    }
    default_ancestor
}

fn move_subtree(n: &mut [Pos], from: usize, right: usize, shift: f32) {
    let subtrees = (n[right].child_index - n[from].child_index) as f32;
    if subtrees != 0.0 {
        n[right].change -= shift / subtrees;
        n[from].change += shift / subtrees;
    }
    n[right].shift += shift;
    n[right].y += shift;
    n[right].modv += shift;
}

fn get_ancestor(n: &[Pos], v: usize, other: usize, default_ancestor: usize) -> usize {
    let a = n[v].ancestor;
    let op = n[other].parent;
    if op.is_some_and(|p| n[p].children.contains(&a)) {
        return a;
    }
    default_ancestor
}

// ---- network ------------------------------------------------------------------------------------

/// `PositionedAdvancement` (AdvancementHolder + x, y) wire bytes.
pub fn encode_positioned(m: &Manager, i: usize, w: &mut Vec<u8>) {
    use mc_protocol::WriteExt;
    use mc_protocol::codec::Encode;
    let a = &m.list[i];
    w.put_str(&a.id);
    match &a.parent {
        Some(p) => {
            w.put_bool(true);
            w.put_str(p);
        }
        None => w.put_bool(false),
    }
    match &a.display {
        Some(d) => {
            w.put_bool(true);
            d.title.encode(w);
            d.description.encode(w);
            // ItemStackTemplate: item, count, component patch
            let icon = d.icon.create();
            let net = match crate::data::installed() {
                Some(r) => icon.to_network(r),
                None => mc_protocol::types::ItemStack::new(icon.item, icon.count),
            };
            w.put_varint(net.item);
            w.put_varint(net.count.max(1));
            w.put_varint(net.added.len() as i32);
            w.put_varint(net.removed.len() as i32);
            for c in &net.added {
                w.put_varint(c.type_id);
                w.extend_from_slice(&c.data);
            }
            for r in &net.removed {
                w.put_varint(*r);
            }
            w.put_varint(d.frame);
            let mut flags = 0i32;
            if d.background.is_some() {
                flags |= 1;
            }
            if d.show_toast {
                flags |= 2;
            }
            if d.hidden {
                flags |= 4;
            }
            w.put_i32(flags);
            if let Some(b) = &d.background {
                w.put_str(b);
            }
        }
        None => w.put_bool(false),
    }
    w.put_varint(a.requirements.len() as i32);
    for g in &a.requirements {
        w.put_varint(g.len() as i32);
        for s in g {
            w.put_str(s);
        }
    }
    w.put_bool(a.sends_telemetry);
    let (x, y) = m.position[i];
    w.put_f32(x);
    w.put_f32(y);
}
