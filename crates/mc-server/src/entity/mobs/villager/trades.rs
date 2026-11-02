//! vanilla trading: `MerchantOffer(s)`, `ItemCost`, `TradeCost`, `TradeSet` / `VillagerTrade`
//! (the 26.3 `trade_set` / `villager_trade` registries, evaluated with agent C's loot engine),
//! `AbstractVillager.addOffersFromTradeSet`, and `ClientboundMerchantOffersPacket`.
//!
//! The merchant *menu* (slots, result, SelectTrade) is agent C2's; it uses [`MerchantOffers`]
//! and the villager API in `super` (`offers`, `notify_trade`, `notify_trade_updated`, …).
//!
//! OWNERSHIP: agent A2.

use std::sync::{Arc, OnceLock};

use mc_nbt::{Compound, List, Tag};
use mc_worldgen::random::Rng;
use serde_json::Value;

use crate::game::ctx::Ctx;
use crate::item::ItemStack;
use crate::loot::condition::Condition;
use crate::loot::function::Function;
use crate::loot::number::{FloatProvider, IntProvider};
use crate::loot::{Holder, LootContext, LootParams};

/// vanilla `ItemCost` (item, count, exact component predicate)
#[derive(Clone, Debug, PartialEq)]
pub struct ItemCost {
    pub item: i32,
    pub count: i32,
    /// vanilla DataComponentExactPredicate (component name, persistent value)
    pub components: Vec<(String, Tag)>,
}

impl ItemCost {
    /// vanilla `itemStack()` (the cost as a stack with the components applied)
    pub fn stack(&self) -> ItemStack {
        let mut s = ItemStack::new(self.item, self.count);
        for (k, v) in &self.components {
            s.set_component(k, v.clone());
        }
        s
    }
    /// vanilla test(stack): same item and every predicate component equal
    pub fn test(&self, s: &ItemStack) -> bool {
        s.item == self.item && self.components.iter().all(|(k, v)| s.component(k).is_some_and(|c| c.as_ref() == v))
    }
    fn to_nbt(&self) -> Compound {
        let mut c = Compound::new();
        c.insert("id".into(), Tag::String(mc_data::registries::ITEM.name_of(self.item as u32).unwrap_or("minecraft:air").into()));
        c.insert("count".into(), Tag::Int(self.count));
        if !self.components.is_empty() {
            let mut comps = Compound::new();
            for (k, v) in &self.components {
                comps.insert(k.clone(), v.clone());
            }
            c.insert("components".into(), Tag::Compound(comps));
        }
        c
    }
    fn from_nbt(c: &Compound) -> Option<ItemCost> {
        let id = c.get("id")?.as_str()?;
        let item = mc_data::registries::ITEM.id_of(&mc_registry::qualified(id))? as i32;
        let count = c.get("count").and_then(|t| t.as_i32()).unwrap_or(1);
        let components = match c.get("components") {
            Some(Tag::Compound(m)) => m.iter().map(|(k, v)| (mc_registry::qualified(k), v.clone())).collect(),
            _ => Vec::new(),
        };
        Some(ItemCost { item, count, components })
    }
    /// vanilla ItemCost.STREAM_CODEC: item holder, count, DataComponentExactPredicate
    fn write(&self, w: &mut Vec<u8>, reg: &dyn crate::item::components::Registries) {
        use mc_protocol::codec::WriteExt;
        w.put_varint(self.item);
        w.put_varint(self.count);
        let mut comps: Vec<(i32, Vec<u8>)> = Vec::new();
        for (k, v) in &self.components {
            if let Some(id) = crate::item::component_type_id(k)
                && let Ok(b) = crate::item::components::nbt_to_net(id, v, reg)
            {
                comps.push((id, b));
            }
        }
        w.put_varint(comps.len() as i32);
        for (id, b) in comps {
            w.put_varint(id);
            w.extend_from_slice(&b);
        }
    }
}

/// vanilla `MerchantOffer`
#[derive(Clone, Debug, PartialEq)]
pub struct MerchantOffer {
    pub base_cost_a: ItemCost,
    pub cost_b: Option<ItemCost>,
    pub result: ItemStack,
    pub uses: i32,
    pub max_uses: i32,
    pub reward_exp: bool,
    pub special_price_diff: i32,
    pub demand: i32,
    pub price_multiplier: f32,
    pub xp: i32,
}

impl MerchantOffer {
    pub fn new(
        cost_a: ItemCost,
        cost_b: Option<ItemCost>,
        result: ItemStack,
        max_uses: i32,
        xp: i32,
        price_multiplier: f32,
    ) -> MerchantOffer {
        MerchantOffer {
            base_cost_a: cost_a,
            cost_b,
            result,
            uses: 0,
            max_uses,
            reward_exp: true,
            special_price_diff: 0,
            demand: 0,
            price_multiplier,
            xp,
        }
    }
    /// vanilla getModifiedCostCount
    fn modified_cost_count(&self, cost: &ItemCost) -> i32 {
        let base = cost.count;
        // Mth.floor(basePrice * demand * priceMultiplier): int × int × float
        let demand_diff = (((base.wrapping_mul(self.demand)) as f32 * self.price_multiplier).floor() as i32).max(0);
        let max = cost.stack().max_stack_size();
        base.wrapping_add(demand_diff).wrapping_add(self.special_price_diff).clamp(1, max)
    }
    /// vanilla getCostA (base cost with demand and special price)
    pub fn cost_a(&self) -> ItemStack {
        self.base_cost_a.stack().copy_with_count(self.modified_cost_count(&self.base_cost_a))
    }
    pub fn base_cost_a_stack(&self) -> ItemStack {
        self.base_cost_a.stack()
    }
    pub fn cost_b(&self) -> ItemStack {
        self.cost_b.as_ref().map(|c| c.stack()).unwrap_or(ItemStack::EMPTY)
    }
    /// vanilla updateDemand
    pub fn update_demand(&mut self) {
        self.demand = self.demand + self.uses - (self.max_uses - self.uses);
    }
    pub fn assemble(&self) -> ItemStack {
        self.result.clone()
    }
    pub fn reset_uses(&mut self) {
        self.uses = 0;
    }
    pub fn increase_uses(&mut self) {
        self.uses += 1;
    }
    pub fn is_out_of_stock(&self) -> bool {
        self.uses >= self.max_uses
    }
    pub fn needs_restock(&self) -> bool {
        self.uses > 0
    }
    /// vanilla satisfiedBy(buyA, buyB)
    pub fn satisfied_by(&self, a: &ItemStack, b: &ItemStack) -> bool {
        if !self.base_cost_a.test(a) || a.count < self.modified_cost_count(&self.base_cost_a) {
            return false;
        }
        match &self.cost_b {
            Some(c) => c.test(b) && b.count >= c.count,
            None => b.is_empty(),
        }
    }
    /// vanilla take(buyA, buyB): consume the payment
    pub fn take(&self, a: &mut ItemStack, b: &mut ItemStack) -> bool {
        if !self.satisfied_by(a, b) {
            return false;
        }
        a.shrink(self.cost_a().count);
        let cb = self.cost_b();
        if !cb.is_empty() {
            b.shrink(cb.count);
        }
        true
    }
    /// vanilla MerchantOffer.CODEC
    pub fn to_nbt(&self) -> Compound {
        let mut c = Compound::new();
        c.insert("buy".into(), Tag::Compound(self.base_cost_a.to_nbt()));
        if let Some(b) = &self.cost_b {
            c.insert("buyB".into(), Tag::Compound(b.to_nbt()));
        }
        if let Some(s) = self.result.to_nbt() {
            c.insert("sell".into(), Tag::Compound(s));
        }
        // vanilla lenientOptionalFieldOf(name, default): defaults are omitted
        for (k, v, d) in [
            ("uses", self.uses, 0),
            ("maxUses", self.max_uses, 4),
            ("specialPrice", self.special_price_diff, 0),
            ("demand", self.demand, 0),
            ("xp", self.xp, 1),
        ] {
            if v != d {
                c.insert(k.into(), Tag::Int(v));
            }
        }
        if !self.reward_exp {
            c.insert("rewardExp".into(), Tag::Byte(0));
        }
        // Float.equals: bit comparison (-0.0 is not the default)
        if self.price_multiplier.to_bits() != 0.0f32.to_bits() {
            c.insert("priceMultiplier".into(), Tag::Float(self.price_multiplier));
        }
        c
    }
    pub fn from_nbt(c: &Compound) -> Option<MerchantOffer> {
        let base_cost_a = ItemCost::from_nbt(c.get("buy")?.as_compound()?)?;
        let cost_b = c.get("buyB").and_then(|t| t.as_compound()).and_then(ItemCost::from_nbt);
        let result = ItemStack::from_nbt(c.get("sell")?.as_compound()?)?;
        let i = |k: &str, d: i32| c.get(k).and_then(|t| t.as_i32()).unwrap_or(d);
        Some(MerchantOffer {
            base_cost_a,
            cost_b,
            result,
            uses: i("uses", 0),
            max_uses: i("maxUses", 4),
            reward_exp: c.get("rewardExp").and_then(|t| t.as_bool()).unwrap_or(true),
            special_price_diff: i("specialPrice", 0),
            demand: i("demand", 0),
            price_multiplier: c.get("priceMultiplier").and_then(|t| t.as_f64()).unwrap_or(0.0) as f32,
            xp: i("xp", 1),
        })
    }
    /// vanilla MerchantOffer.writeToStream
    pub fn write(&self, w: &mut Vec<u8>, reg: &dyn crate::item::components::Registries) {
        use mc_protocol::codec::{FieldCodec, WriteExt};
        self.base_cost_a.write(w, reg);
        // vanilla ItemStack.STREAM_CODEC (= the optional codec, never empty here)
        mc_protocol::types::OptionalItem::enc(&self.result.to_network(reg), w);
        match &self.cost_b {
            Some(b) => {
                w.put_bool(true);
                b.write(w, reg);
            }
            None => w.put_bool(false),
        }
        w.put_bool(self.is_out_of_stock());
        w.extend_from_slice(&self.uses.to_be_bytes());
        w.extend_from_slice(&self.max_uses.to_be_bytes());
        w.extend_from_slice(&self.xp.to_be_bytes());
        w.extend_from_slice(&self.special_price_diff.to_be_bytes());
        w.extend_from_slice(&self.price_multiplier.to_be_bytes());
        w.extend_from_slice(&self.demand.to_be_bytes());
    }
}

/// vanilla `MerchantOffers`
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MerchantOffers(pub Vec<MerchantOffer>);

impl MerchantOffers {
    /// vanilla getRecipeFor(buyA, buyB, selectionHint)
    pub fn recipe_for(&self, a: &ItemStack, b: &ItemStack, hint: i32) -> Option<usize> {
        if hint > 0 && (hint as usize) < self.0.len() {
            return self.0[hint as usize].satisfied_by(a, b).then_some(hint as usize);
        }
        self.0.iter().position(|o| o.satisfied_by(a, b))
    }
    /// vanilla CODEC: `{Recipes: [offer…]}`
    pub fn to_nbt(&self) -> Compound {
        let mut c = Compound::new();
        let list: Vec<Compound> = self.0.iter().map(|o| o.to_nbt()).collect();
        c.insert("Recipes".into(), Tag::List(if list.is_empty() { List::Empty } else { List::Compound(list) }));
        c
    }
    pub fn from_nbt(c: &Compound) -> MerchantOffers {
        let mut v = Vec::new();
        if let Some(Tag::List(l)) = c.get("Recipes") {
            for t in l.iter() {
                if let Some(o) = t.as_compound().and_then(MerchantOffer::from_nbt) {
                    v.push(o);
                }
            }
        }
        MerchantOffers(v)
    }
}

/// vanilla `ClientboundMerchantOffersPacket` payload (container id, offers, level, xp,
/// showProgress, canRestock), ready to send.
pub fn merchant_offers_packet(
    container_id: i32,
    offers: &MerchantOffers,
    level: i32,
    xp: i32,
    show_progress: bool,
    can_restock: bool,
    reg: &dyn crate::item::components::Registries,
) -> Vec<u8> {
    use mc_protocol::codec::WriteExt;
    let mut w = Vec::new();
    w.put_varint(mc_data::packets::play::clientbound::MERCHANT_OFFERS);
    w.put_varint(container_id);
    w.put_varint(offers.0.len() as i32);
    for o in &offers.0 {
        o.write(&mut w, reg);
    }
    w.put_varint(level);
    w.put_varint(xp);
    w.put_bool(show_progress);
    w.put_bool(can_restock);
    w
}

// ---- trade data (data-pack registries) ----------------------------------------------------------

/// vanilla `TradeCost`
#[derive(Clone, Debug)]
struct TradeCost {
    item: i32,
    count: Holder<IntProvider>,
    components: Vec<(String, Tag)>,
}

impl TradeCost {
    fn parse(v: &Value, tags: &crate::predicate::Tags) -> Result<TradeCost, String> {
        let o = v.as_object().ok_or("trade cost must be an object")?;
        let id = o.get("id").and_then(|x| x.as_str()).ok_or("trade cost needs id")?;
        let item = mc_data::registries::ITEM.id_of(&mc_registry::qualified(id)).ok_or_else(|| format!("unknown item {id}"))? as i32;
        let count = match o.get("count") {
            Some(c) => IntProvider::parse_holder(c, tags)?,
            None => Holder::Direct(Arc::new(IntProvider::Constant(1))),
        };
        let components = match o.get("components").and_then(|c| c.as_object()) {
            Some(m) => m
                .iter()
                .map(|(k, v)| {
                    let q = mc_registry::qualified(k);
                    let t = crate::loot::function::component_value(&q, v);
                    (q, t)
                })
                .collect(),
            None => Vec::new(),
        };
        Ok(TradeCost { item, count, components })
    }
    /// vanilla toItemCost(lootContext, additionalCost)
    fn to_item_cost(&self, lc: &mut LootContext, additional: i32) -> ItemCost {
        let n = match lc.int_provider(&self.count) {
            Some(p) => p.get_int(lc),
            None => 1,
        };
        let max = ItemStack::new(self.item, 1).max_stack_size();
        ItemCost { item: self.item, count: n.wrapping_add(additional).clamp(0, max), components: self.components.clone() }
    }
}

/// vanilla `VillagerTrade`
#[derive(Clone, Debug)]
struct VillagerTrade {
    wants: TradeCost,
    additional_wants: Option<TradeCost>,
    gives: crate::recipe::Template,
    max_uses: Holder<IntProvider>,
    xp: Holder<IntProvider>,
    reputation_discount: Holder<FloatProvider>,
    merchant_predicate: Option<Holder<Condition>>,
    given_item_modifier: Option<Holder<Function>>,
    double_price_enchantments: Option<Vec<String>>,
}

impl VillagerTrade {
    fn parse(v: &Value, tags: &crate::predicate::Tags) -> Result<VillagerTrade, String> {
        let o = v.as_object().ok_or("villager trade must be an object")?;
        let ip = |k: &str, d: i32| -> Result<Holder<IntProvider>, String> {
            match o.get(k) {
                Some(x) => IntProvider::parse_holder(x, tags),
                None => Ok(Holder::Direct(Arc::new(IntProvider::Constant(d)))),
            }
        };
        let reputation_discount = match o.get("reputation_discount") {
            Some(x) => FloatProvider::parse_holder(x, tags)?,
            None => Holder::Direct(Arc::new(FloatProvider::Constant(0.0))),
        };
        Ok(VillagerTrade {
            wants: TradeCost::parse(o.get("wants").ok_or("trade needs wants")?, tags)?,
            additional_wants: o.get("additional_wants").map(|x| TradeCost::parse(x, tags)).transpose()?,
            gives: crate::recipe::Template::parse(o.get("gives").ok_or("trade needs gives")?)?,
            max_uses: ip("max_uses", 4)?,
            xp: ip("xp", 1)?,
            reputation_discount,
            merchant_predicate: o
                .get("merchant_predicate")
                .map(|x| crate::loot::parse_holder(x, |v| Condition::parse(v, tags)))
                .transpose()?,
            given_item_modifier: o.get("given_item_modifier").map(|x| Function::parse_holder(x, tags)).transpose()?,
            double_price_enchantments: o.get("double_trade_price_enchantments").map(|x| holder_set_names(x, "minecraft:enchantment")),
        })
    }
    /// vanilla getOffer(lootContext)
    fn get_offer(&self, lc: &mut LootContext) -> Option<MerchantOffer> {
        if self.merchant_predicate.is_some() && !lc.test(&self.merchant_predicate) {
            return None;
        }
        let mut result = self.gives.create();
        if let Some(f) = &self.given_item_modifier {
            result = lc.apply(f, result);
            if result.is_empty() {
                return None;
            }
        }
        let mut additional = 0;
        if let Some(t) = result.component("minecraft:additional_trade_cost").and_then(|t| t.as_i32()) {
            additional = t;
        }
        result.remove_component("minecraft:additional_trade_cost");
        if let Some(set) = &self.double_price_enchantments
            && let Some(Tag::Compound(st)) = result.component("minecraft:stored_enchantments").map(|c| c.into_owned())
        {
            // ItemEnchantments: {levels: {id: level}} or the flat map form
            let levels = match st.get("levels") {
                Some(Tag::Compound(l)) => l.clone(),
                _ => st.clone(),
            };
            if levels.keys().any(|k| set.contains(&mc_registry::qualified(k))) {
                additional *= 2;
            }
        }
        let cost = self.wants.to_item_cost(lc, additional);
        if cost.count < 1 {
            return None;
        }
        let cost_b = self.additional_wants.as_ref().map(|t| t.to_item_cost(lc, 0));
        if cost_b.as_ref().is_some_and(|c| c.count < 1) {
            return None;
        }
        let max_uses = lc.int_provider(&self.max_uses).map(|p| p.get_int(lc)).unwrap_or(4).max(1);
        let xp = lc.int_provider(&self.xp).map(|p| p.get_int(lc)).unwrap_or(1).max(0);
        let disc = lc.float_provider(&self.reputation_discount).map(|p| p.get_float(lc)).unwrap_or(0.0).max(0.0);
        Some(MerchantOffer::new(cost, cost_b, result, max_uses, xp, disc))
    }
}

/// A `HolderSet` given as a tag (`#…`), a single id or a list → entry names.
fn holder_set_names(v: &Value, registry: &str) -> Vec<String> {
    let _ = registry;
    match v {
        Value::String(s) => vec![mc_registry::qualified(s.trim_start_matches('#'))],
        Value::Array(a) => a.iter().filter_map(|x| x.as_str()).map(mc_registry::qualified).collect(),
        _ => Vec::new(),
    }
}

/// vanilla `TradeSet`
#[derive(Clone, Debug)]
struct TradeSet {
    trades: Vec<String>,
    amount: Holder<IntProvider>,
    allow_duplicates: bool,
    random_sequence: Option<String>,
}

/// The parsed registries (built from `GameData` on first use).
struct TradeData {
    sets: std::collections::HashMap<String, TradeSet>,
    trades: std::collections::HashMap<String, VillagerTrade>,
}

fn data(ctx: &Ctx) -> &'static TradeData {
    static DATA: OnceLock<TradeData> = OnceLock::new();
    DATA.get_or_init(|| {
        let regs = &ctx.shared.data.registries;
        let tags = crate::predicate::Tags::new(regs);
        let mut trades = std::collections::HashMap::new();
        if let Some(m) = regs.registries.get("minecraft:villager_trade") {
            for (k, v) in m {
                match VillagerTrade::parse(v, &tags) {
                    Ok(t) => {
                        trades.insert(mc_registry::qualified(k), t);
                    }
                    Err(e) => tracing::error!("villager trade {k}: {e}"),
                }
            }
        }
        let trade_names = tags.names("minecraft:villager_trade");
        let tag_map = regs.all_tags().get("minecraft:villager_trade").cloned().unwrap_or_default();
        let mut sets = std::collections::HashMap::new();
        if let Some(m) = regs.registries.get("minecraft:trade_set") {
            for (k, v) in m {
                let Some(o) = v.as_object() else { continue };
                let list: Vec<String> = match o.get("trades") {
                    Some(Value::String(s)) if s.starts_with('#') => {
                        let tag = mc_registry::qualified(&s[1..]);
                        let ids = tag_map.get(&tag).or_else(|| tag_map.get(&format!("#{tag}"))).cloned().unwrap_or_default();
                        ids.into_iter().filter_map(|i| trade_names.get(i as usize).cloned()).collect()
                    }
                    Some(Value::String(s)) => vec![mc_registry::qualified(s)],
                    Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str()).map(mc_registry::qualified).collect(),
                    _ => Vec::new(),
                };
                let amount = match o.get("amount").map(|a| IntProvider::parse_holder(a, &tags)) {
                    Some(Ok(a)) => a,
                    _ => {
                        tracing::error!("trade set {k}: bad amount");
                        continue;
                    }
                };
                sets.insert(
                    mc_registry::qualified(k),
                    TradeSet {
                        trades: list,
                        amount,
                        allow_duplicates: o.get("allow_duplicates").and_then(|b| b.as_bool()).unwrap_or(false),
                        random_sequence: o.get("random_sequence").and_then(|r| r.as_str()).map(mc_registry::qualified),
                    },
                );
            }
        }
        TradeData { sets, trades }
    })
}

/// vanilla `AbstractVillager.addOffersFromTradeSet(level, offers, tradeSet)` with the villager
/// snapshot as THIS_ENTITY at `origin`.
pub fn add_offers_from_trade_set(
    ctx: &mut Ctx,
    offers: &mut MerchantOffers,
    set_id: &str,
    this: crate::predicate::entity::EntitySnapshot,
    origin: mc_protocol::types::Vec3,
) {
    let d = data(ctx);
    let Some(set) = d.sets.get(set_id) else {
        tracing::debug!("Missing expected trade set {set_id}");
        return;
    };
    let params = LootParams {
        origin: Some(origin),
        this_entity: Some(Arc::new(this)),
        additional_cost_component_allowed: true,
        ..Default::default()
    };
    let res = crate::item::resources::get();
    let run = |ctx: &mut Ctx, rng: &mut dyn Rng| {
        let world = crate::loot::world::CtxWorld { ctx: &*ctx };
        let mut lc = LootContext::new(&params, rng, &world, &res);
        let n = lc.int_provider(&set.amount).map(|p| p.get_int(&mut lc)).unwrap_or(0);
        let mut left: Vec<&String> = set.trades.iter().collect();
        let mut found = 0;
        let mut out = Vec::new();
        while found < n && !left.is_empty() {
            if set.allow_duplicates {
                let roll = lc.rng.next_int_bound(left.len() as i32) as usize;
                match d.trades.get(left[roll]).and_then(|t| t.get_offer(&mut lc)) {
                    Some(o) => {
                        out.push(o);
                        found += 1;
                    }
                    None => {
                        left.remove(roll);
                    }
                }
            } else {
                let roll = lc.rng.next_int_bound(left.len() as i32) as usize;
                let t = left.remove(roll);
                if let Some(o) = d.trades.get(t).and_then(|t| t.get_offer(&mut lc)) {
                    out.push(o);
                    found += 1;
                }
            }
        }
        out
    };
    let new = match &set.random_sequence {
        Some(key) => crate::loot::sequences::with_sequence(key, |rng| run(ctx, rng)),
        None => {
            let mut rng = std::mem::replace(&mut ctx.level.random, mc_worldgen::random::LegacyRandom::new(0));
            let out = run(ctx, &mut rng);
            ctx.level.random = rng;
            out
        }
    };
    offers.0.extend(new);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emerald(n: i32) -> ItemCost {
        ItemCost { item: mc_data::registries::ITEM.id_of("minecraft:emerald").unwrap() as i32, count: n, components: vec![] }
    }

    #[test]
    fn prices_follow_demand_and_special_price() {
        let mut o = MerchantOffer::new(emerald(10), None, ItemStack::of("minecraft:bread", 6).unwrap(), 12, 2, 0.05);
        assert_eq!(o.cost_a().count, 10);
        o.uses = 12;
        o.update_demand(); // 0 + 12 - 0 = 12
        assert_eq!(o.demand, 12);
        // floor(10 * 12 * 0.05) = 6
        assert_eq!(o.cost_a().count, 16);
        o.special_price_diff = -20;
        assert_eq!(o.cost_a().count, 1, "clamped to 1");
        let mut a = ItemStack::of("minecraft:emerald", 3).unwrap();
        let mut b = ItemStack::EMPTY;
        assert!(o.take(&mut a, &mut b));
        assert_eq!(a.count, 2);
        let nbt = o.to_nbt();
        assert_eq!(MerchantOffer::from_nbt(&nbt).unwrap(), o);
    }

    #[test]
    fn offers_packet_layout() {
        let o = MerchantOffer::new(emerald(1), Some(emerald(2)), ItemStack::of("minecraft:stone", 1).unwrap(), 4, 1, 0.0);
        let reg = crate::item::components::StaticRegistries;
        let p = merchant_offers_packet(3, &MerchantOffers(vec![o]), 2, 15, true, true, &reg);
        assert_eq!(p[0] as i32, mc_data::packets::play::clientbound::MERCHANT_OFFERS);
        assert_eq!(p[1], 3);
        assert_eq!(p[2], 1, "one offer");
        // tail: level 2, xp 15, showProgress, canRestock
        assert_eq!(&p[p.len() - 4..], &[2, 15, 1, 1]);
    }
}
