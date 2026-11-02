//! vanilla `ZombieVillager` state and the villager ⇄ zombie villager conversions
//! (`Zombie.killedEntity` / `convertVillagerToZombieVillager`, curing with a golden apple under
//! weakness, `finishConversion`). The zombie behaviour itself is `zombie::Zombie` with
//! `Variant::ZombieVillager`.
//!
//! OWNERSHIP: agent A2.

use mc_nbt::{Compound, Tag};
use uuid::Uuid;

use crate::block::InteractionResult;
use crate::entity::mobs::villager::data::{self as vdata, VillagerData};
use crate::entity::mobs::villager::gossip::GossipContainer;
use crate::entity::mobs::villager::trades::MerchantOffers;
use crate::entity::mobs::villager::{self, Villager};
use crate::entity::mobs::{GroupData, SpawnReason};
use crate::entity::{DataValue, EntityBase, SynchedData};
use crate::game::ctx::Ctx;

/// ZombieVillager synched data (after Zombie's 16..18)
pub mod slots {
    pub const CONVERTING: u8 = 19;
    pub const VILLAGER_DATA: u8 = 20;
    pub const DATA_FINALIZED: u8 = 21;
}

pub const KEYS: &[&str] = &["VillagerData", "VillagerDataFinalized", "Offers", "Gossips", "ConversionTime", "ConversionPlayer", "Xp"];

/// vanilla VILLAGER_CONVERSION_WAIT_MIN / MAX
const WAIT_MIN: i32 = 3600;
const WAIT_MAX: i32 = 6000;

#[derive(Clone, Debug)]
pub struct ZvState {
    pub data: VillagerData,
    pub conversion_time: i32,
    pub starter: Option<Uuid>,
    pub gossips: Option<GossipContainer>,
    pub offers: Option<MerchantOffers>,
    pub xp: i32,
}

impl Default for ZvState {
    fn default() -> Self {
        ZvState {
            data: VillagerData::new(vdata::PLAINS, vdata::NONE, 1),
            conversion_time: -1,
            starter: None,
            gossips: None,
            offers: None,
            xp: 0,
        }
    }
}

impl ZvState {
    pub fn define(&self, d: &mut SynchedData) {
        d.define(slots::CONVERTING, DataValue::Bool(false));
        d.define(slots::VILLAGER_DATA, DataValue::Raw(vdata::SERIALIZER_VILLAGER_DATA, self.data.network()));
        d.define(slots::DATA_FINALIZED, DataValue::Bool(false));
    }
    /// vanilla initializeZombieVillagerData(random): a random registered profession
    pub fn construct_random(&mut self, e: &mut EntityBase, r: &mut mc_worldgen::random::LegacyRandom) {
        let p = r.next_int_bound(vdata::PROFESSIONS.len() as i32) as u8;
        let d = VillagerData { profession: p, ..self.data };
        self.data = d;
        e.data.set(slots::VILLAGER_DATA, DataValue::Raw(vdata::SERIALIZER_VILLAGER_DATA, d.network()));
    }
    /// vanilla setVillagerData (a profession change drops the trade offers)
    pub fn set_villager_data(&mut self, e: &mut EntityBase, d: VillagerData) {
        if d.profession != self.data.profession {
            self.offers = None;
        }
        self.data = d;
        e.data.set(slots::VILLAGER_DATA, DataValue::Raw(vdata::SERIALIZER_VILLAGER_DATA, d.network()));
    }
    pub fn finalized(e: &EntityBase) -> bool {
        e.data.bool(slots::DATA_FINALIZED)
    }
    pub fn set_finalized(e: &mut EntityBase, v: bool) {
        e.data.set(slots::DATA_FINALIZED, DataValue::Bool(v));
    }
    pub fn is_converting(e: &EntityBase) -> bool {
        e.data.bool(slots::CONVERTING)
    }
    /// vanilla finalizeVillagerType: the biome's villager type unless finalized
    pub fn finalize_villager_type(&mut self, e: &mut EntityBase, ctx: &Ctx) {
        if !Self::finalized(e) {
            let bid = ctx.biome_at(e.block_position());
            let name = ctx.level.biomes.get(bid as usize).cloned().unwrap_or_default();
            let d = VillagerData { ty: vdata::type_by_biome(&name), ..self.data };
            self.set_villager_data(e, d);
            Self::set_finalized(e, true);
        }
    }
    pub fn save(&self, e: &EntityBase, out: &mut Compound) {
        out.insert("VillagerData".into(), Tag::Compound(self.data.to_nbt()));
        out.insert("VillagerDataFinalized".into(), Tag::Byte(Self::finalized(e) as i8));
        match &self.offers {
            Some(o) => out.insert("Offers".into(), Tag::Compound(o.to_nbt())),
            None => out.shift_remove("Offers"),
        };
        match &self.gossips {
            Some(g) => out.insert("Gossips".into(), g.to_nbt()),
            None => out.shift_remove("Gossips"),
        };
        out.insert("ConversionTime".into(), Tag::Int(if Self::is_converting(e) { self.conversion_time } else { -1 }));
        match &self.starter {
            Some(u) => out.insert("ConversionPlayer".into(), crate::entity::persist::uuid_tag(u)),
            None => out.shift_remove("ConversionPlayer"),
        };
        out.insert("Xp".into(), Tag::Int(self.xp));
    }
    pub fn load(&mut self, e: &mut EntityBase, ctx_difficulty: Option<i32>, c: &Compound) {
        let data = c.get("VillagerData").and_then(|t| t.as_compound()).map(VillagerData::from_nbt);
        if c.get("VillagerDataFinalized").and_then(|v| v.as_bool()).unwrap_or(false) || data.is_some() {
            Self::set_finalized(e, true);
            if let Some(d) = data {
                self.data = d;
                e.data.set(slots::VILLAGER_DATA, DataValue::Raw(vdata::SERIALIZER_VILLAGER_DATA, d.network()));
            }
        }
        self.offers = c.get("Offers").and_then(|t| t.as_compound()).map(MerchantOffers::from_nbt);
        self.gossips = c.get("Gossips").map(GossipContainer::from_nbt);
        let ct = c.get("ConversionTime").and_then(|t| t.as_i32()).unwrap_or(-1);
        if ct != -1 {
            let starter = c.get("ConversionPlayer").and_then(crate::entity::persist::uuid_from_tag);
            self.start_converting(e, ctx_difficulty, starter, ct);
        } else {
            e.data.set(slots::CONVERTING, DataValue::Bool(false));
            self.conversion_time = -1;
        }
        self.xp = c.get("Xp").and_then(|t| t.as_i32()).unwrap_or(0);
    }
    /// vanilla startConverting(player, time): weakness off, strength for the duration, event 16
    pub fn start_converting(&mut self, e: &mut EntityBase, difficulty: Option<i32>, player: Option<Uuid>, time: i32) {
        self.starter = player;
        self.conversion_time = time;
        e.data.set(slots::CONVERTING, DataValue::Bool(true));
        let kind = e.kind;
        let st = e.liv();
        st.remove_effect(crate::entity::effects::id::WEAKNESS);
        // vanilla min(difficulty id - 1, 0), which MobEffectInstance clamps to 0..=255: always 0
        let _ = difficulty;
        let amp = 0;
        st.add_effect(kind, crate::entity::effects::EffectInstance::simple(crate::entity::effects::id::STRENGTH, time, amp));
        crate::combat::packets::broadcast_entity_event(e, 16);
    }
}

/// vanilla ZombieVillager.mobInteract: a golden apple under weakness starts the cure
pub fn mob_interact(zv: &mut ZvState, e: &mut EntityBase, ctx: &mut Ctx, player: usize, main_hand: bool) -> InteractionResult {
    let stack = ctx.players[player].item_in_hand(main_hand).clone();
    if !stack.is("minecraft:golden_apple") {
        return InteractionResult::Pass;
    }
    if !e.liv().effects.has(crate::entity::effects::id::WEAKNESS) {
        return InteractionResult::Consume;
    }
    crate::combat::items::use_player_item(ctx, player, main_hand);
    let time = e.liv().random.next_int_bound(WAIT_MAX - WAIT_MIN + 1) + WAIT_MIN;
    let uuid = ctx.players[player].profile.id;
    zv.start_converting(e, Some(ctx.world.difficulty as i32), Some(uuid), time);
    InteractionResult::Success
}

/// vanilla getConversionProgress: 1 + extra from `#speeds_up_zombie_villager_curing` blocks
pub fn conversion_progress(e: &mut EntityBase, ctx: &Ctx) -> i32 {
    let mut amount = 1;
    if e.liv().random.next_float() < 0.01 {
        let mut special = 0;
        let (x0, y0, z0) = (e.pos.x as i32, e.pos.y as i32, e.pos.z as i32);
        let mut xx = x0 - 4;
        while xx < x0 + 4 && special < 14 {
            let mut yy = y0 - 4;
            while yy < y0 + 4 && special < 14 {
                let mut zz = z0 - 4;
                while zz < z0 + 4 && special < 14 {
                    let s = ctx.block_state(mc_protocol::types::BlockPos::new(xx, yy, zz));
                    if crate::block::tags::state_has(s, "minecraft:speeds_up_zombie_villager_curing") {
                        if e.liv().random.next_float() < 0.3 {
                            amount += 1;
                        }
                        special += 1;
                    }
                    zz += 1;
                }
                yy += 1;
            }
            xx += 1;
        }
    }
    amount
}

/// vanilla EquipmentSlot.getIndex() (index within its type)
fn slot_index(s: crate::combat::items::Slot) -> usize {
    use crate::combat::items::Slot;
    match s {
        Slot::MainHand | Slot::Feet | Slot::Body | Slot::Saddle => 0,
        Slot::OffHand | Slot::Legs => 1,
        Slot::Chest => 2,
        Slot::Head => 3,
    }
}

/// vanilla ZombieVillager.finishConversion: back to a villager with its data, gossips, offers
/// and xp; the curing player's reputation and nausea.
pub fn finish_conversion(zv: &mut ZvState, mob: &crate::entity::ai::Mob, e: &mut EntityBase, ctx: &mut Ctx) {
    let finalized = ZvState::finalized(e);
    // vanilla dropPreservedEquipment(level, !prevent_armor_change): guaranteed drops fall,
    // binding-cursed items move into the villager's inventory (slot index + 300)
    let mut preserved: Vec<(crate::combat::items::Slot, crate::item::ItemStack)> = Vec::new();
    for slot in crate::combat::items::Slot::ALL {
        let stack = e.liv().equipment[slot as usize].clone();
        if stack.is_empty() {
            continue;
        }
        if crate::entity::mobs::pickup::has_prevent_armor_change(&stack) {
            preserved.push((slot, stack));
        } else if mob.drop_chances[slot as usize] > 1.0 {
            e.liv().equipment[slot as usize] = crate::item::ItemStack::EMPTY;
            crate::entity::living::hurt::spawn_at_location(ctx, e, stack, 0.0);
        }
    }
    let silent = e.data.bool(crate::entity::data::base::SILENT);
    let bp = e.block_position();
    let vk = crate::entity::types::kind("minecraft:villager");
    let Some(h) = crate::entity::mobs::convert_to(ctx, e, mob, vk, false, false) else { return };
    let Some(mut ent) = ctx.level.entities.take(h) else { return };
    {
        let crate::entity::Entity { base, logic } = &mut *ent;
        if let Some(v) = logic.as_any_mut().downcast_mut::<Villager>() {
            for (slot, stack) in preserved {
                let i = slot_index(slot);
                if i < v.inventory.len() {
                    v.inventory[i] = stack;
                }
            }
            v.set_data_finalized(base, finalized);
            v.set_villager_data(base, zv.data);
            if let Some(g) = zv.gossips.take() {
                v.gossips = g;
            }
            if let Some(o) = &zv.offers {
                v.offers = Some(o.clone());
            }
            v.villager_xp = zv.xp;
        }
        logic.finalize_spawn(base, ctx, SpawnReason::Conversion, &mut GroupData::default());
        if let Some(v) = logic.as_any_mut().downcast_mut::<Villager>()
            && let Some(u) = zv.starter
            && ctx.players.iter().any(|p| p.profile.id == u && !p.removed)
        {
            // vanilla CURED_ZOMBIE_VILLAGER criterion (advancements: agent C2) +
            // onReputationEvent(ZOMBIE_VILLAGER_CURED, player, villager)
            v.on_reputation_event(base, ctx, villager::Reputation::ZombieVillagerCured, u);
        }
        let kind = base.kind;
        base.liv().add_effect(kind, crate::entity::effects::EffectInstance::simple(crate::entity::effects::id::NAUSEA, 200, 0));
    }
    ctx.level.entities.put_back(h, ent);
    if !silent {
        ctx.level_event(None, 1027, bp, 0);
    }
}

/// vanilla Zombie.convertVillagerToZombieVillager (from `killedEntity`); `killer_silent` /
/// `killer_pos` for the infection sound (1026).
pub fn convert_villager(
    ctx: &mut Ctx,
    v: &mut Villager,
    ve: &mut EntityBase,
    killer_silent: bool,
    killer_pos: mc_protocol::types::BlockPos,
) -> bool {
    let finalized = Villager::data_finalized(ve);
    let data = v.data;
    let gossips = v.gossips.clone();
    let offers = v.offers(ve, ctx).clone();
    let xp = v.villager_xp;
    let zk = crate::entity::types::kind("minecraft:zombie_villager");
    let Some(h) = crate::entity::mobs::convert_to(ctx, ve, &v.mob, zk, true, true) else { return false };
    let Some(mut ent) = ctx.level.entities.take(h) else { return false };
    {
        let crate::entity::Entity { base, logic } = &mut *ent;
        ZvState::set_finalized(base, finalized);
        let mut group = GroupData { zombie: Some((false, true)), ..Default::default() };
        logic.finalize_spawn(base, ctx, SpawnReason::Conversion, &mut group);
        if let Some(z) = logic.as_any_mut().downcast_mut::<crate::entity::mobs::zombie::Zombie>()
            && let Some(zv) = z.zv.as_deref_mut()
        {
            zv.set_villager_data(base, data);
            zv.gossips = Some(gossips);
            zv.offers = Some(offers);
            zv.xp = xp;
        }
    }
    ctx.level.entities.put_back(h, ent);
    if !killer_silent {
        ctx.level_event(None, 1026, killer_pos, 0);
    }
    true
}
