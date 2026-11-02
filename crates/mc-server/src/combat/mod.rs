//! Combat and the player's living side: damage dispatch between players and entities, player
//! hurt/death/respawn, food, attacks, shields, totems, explosions, the combat packets.
//!
//! * [`hurt`] — the single entry point to damage anything (`Target::Player` / `Target::Entity`).
//! * [`player`] — vanilla `Player`/`ServerPlayer` hurt, death screen, respawn, living tick.
//! * [`attack`] — `Player.attack` (cooldown, crits, sweeping, knockback) and entity interaction.
//! * [`food`] — `FoodData` (exhaustion, saturation, natural regeneration, starvation).
//! * [`explosion`] — `ServerExplosion` (affected blocks, entity damage/knockback).
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

pub mod admin;
pub mod attack;
pub mod commands;
pub mod enchant;
pub mod equipment;
pub mod explosion;
pub mod food;
pub mod items;
pub mod loot;
pub mod packets;
pub mod player;
pub mod totem;

use mc_protocol::Component;
use mc_protocol::types::Vec3;

use crate::entity::damage::{Actor, DamageSource};
use crate::entity::living::LivingState;
use crate::entity::{EntityBase, Handle};
use crate::game::ctx::Ctx;
use crate::game::player::Player;

/// Per-player combat state (vanilla `LivingEntity` + `Player` + `ServerPlayer` fields mcrs
/// did not have; `Player::health/food/saturation` stay the canonical values).
#[derive(Clone, Debug)]
pub struct PlayerCombat {
    pub living: LivingState,
    /// vanilla FoodData.exhaustionLevel / tickTimer
    pub exhaustion: f32,
    pub food_tick_timer: i32,
    /// vanilla attackStrengthTicker / itemSwapTicker
    pub attack_strength_ticker: i32,
    pub item_swap_ticker: i32,
    pub last_item_in_main_hand: crate::item::ItemStack,
    /// vanilla Entity.fallDistance (server-side from the client's moves)
    pub fall_distance: f64,
    /// vanilla remainingFireTicks / air supply / ticks frozen
    pub remaining_fire_ticks: i32,
    pub air_supply: i32,
    pub ticks_frozen: i32,
    /// vanilla ServerPlayer.lastSentHealth / lastSentFood / lastFoodSaturationZero
    pub last_sent_health: f32,
    pub last_sent_food: i32,
    pub last_food_saturation_zero: bool,
    /// vanilla respawn config: (dimension, pos, yaw, pitch, forced)
    pub respawn: Option<RespawnConfig>,
    /// vanilla lastDeathLocation (dimension, pos)
    pub last_death: Option<(String, mc_protocol::types::BlockPos)>,
    /// The player entity was removed from tracking 20 ticks after death (vanilla tickDeath).
    pub removed_after_death: bool,
    /// vanilla useItem state (shield blocking): (main hand?, ticks used)
    pub using_item: Option<(bool, i32)>,
    /// vanilla ItemCooldowns (item id → (start tick, end tick))
    pub cooldowns: Vec<(i32, u64, u64)>,
    pub tick_count: i32,
    /// guards against re-entrant living operations on this player
    pub busy: bool,
    pub was_on_ground: bool,
    pub first_tick: bool,
    /// vanilla server-side deltaMovement of the player (knockback, explosions; decays ×0.98)
    pub delta: Vec3,
    /// vanilla syncVelocity (hurtMarked): send the motion with the next tracking pass
    pub sync_velocity: bool,
    /// vanilla getKnownMovement (the last client movement delta)
    pub known_movement: Vec3,
    /// vanilla mainSupportingBlockPos / onGroundNoBlocks (fall damage target block)
    pub main_supporting_block: Option<mc_protocol::types::BlockPos>,
    pub on_ground_no_blocks: bool,
    /// vanilla isSwimming (shared flag 4, from updateSwimming)
    pub swimming: bool,
    /// vanilla LivingEntity DATA_ARROW_COUNT_ID (arrows stuck in the player, slot 12)
    pub arrow_count: i32,
    /// vanilla Entity.vehicle (network id) — riding (agent A2, `entity::riding`)
    pub vehicle: Option<i32>,
    /// vanilla ServerPlayer.lastClientInput (ServerboundPlayerInputPacket flags)
    pub last_input: u8,
    /// vanilla Entity.boardingCooldown
    pub boarding_cooldown: i32,
    /// vanilla Entity.portalProcess / portalCooldown (`entity::portal`)
    pub portal: Option<crate::entity::portal::PortalProcess>,
    pub portal_cooldown: i32,
    /// vanilla shared flag 7 (`isFallFlying`, elytra) and `fallFlyTicks`
    pub fall_flying: bool,
    pub fall_fly_ticks: i32,
    /// vanilla autoSpinAttackTicks (riptide; living flag 4 while > 0)
    pub auto_spin_attack_ticks: i32,
}

/// vanilla ServerPlayer.RespawnConfig
#[derive(Clone, Debug, PartialEq)]
pub struct RespawnConfig {
    pub dimension: String,
    pub pos: mc_protocol::types::BlockPos,
    pub yaw: f32,
    pub pitch: f32,
    pub forced: bool,
}

impl PlayerCombat {
    pub fn new() -> PlayerCombat {
        let kind = crate::entity::types::kind("minecraft:player");
        PlayerCombat {
            living: LivingState::new(kind, rand::random()),
            exhaustion: 0.0,
            food_tick_timer: 0,
            attack_strength_ticker: 0,
            item_swap_ticker: 0,
            last_item_in_main_hand: crate::item::ItemStack::EMPTY,
            fall_distance: 0.0,
            remaining_fire_ticks: -20,
            air_supply: crate::entity::living::MAX_AIR,
            ticks_frozen: 0,
            last_sent_health: -1.0e8,
            last_sent_food: -99_999_999,
            last_food_saturation_zero: true,
            respawn: None,
            last_death: None,
            removed_after_death: false,
            using_item: None,
            cooldowns: Vec::new(),
            tick_count: 0,
            busy: false,
            was_on_ground: true,
            first_tick: true,
            delta: Vec3::ZERO,
            sync_velocity: false,
            known_movement: Vec3::ZERO,
            main_supporting_block: None,
            on_ground_no_blocks: false,
            swimming: false,
            arrow_count: 0,
            vehicle: None,
            last_input: 0,
            boarding_cooldown: 0,
            portal: None,
            portal_cooldown: 0,
            fall_flying: false,
            fall_fly_ticks: 0,
            auto_spin_attack_ticks: 0,
        }
    }
}

impl Default for PlayerCombat {
    fn default() -> Self {
        Self::new()
    }
}

/// What to damage.
#[derive(Clone, Copy, Debug)]
pub enum Target {
    Player(usize),
    Entity(Handle),
}

/// Damage anything (vanilla `target.hurtServer(level, source, amount)`). An entity that is
/// currently taken out of the store (ticking) cannot be reached through its handle; callers
/// ticking it call its logic directly.
pub fn hurt(ctx: &mut Ctx, target: Target, src: &DamageSource, amount: f32) -> bool {
    match target {
        Target::Player(i) => player::hurt_player(ctx, i, src, amount),
        Target::Entity(h) => {
            let Some(mut e) = ctx.level.entities.take(h) else { return false };
            let ok = e.logic.hurt(&mut e.base, ctx, src, amount);
            let removed = e.base.removed.is_some();
            ctx.level.entities.put_back(h, e);
            if removed {
                ctx.remove_entity(h);
            }
            ok
        }
    }
}

/// Find a damage target by network id in this level (players first).
pub fn target_of_id(ctx: &Ctx, id: i32) -> Option<Target> {
    if let Some(i) = ctx.players.iter().position(|p| p.entity_id == id && p.level == ctx.li && !p.removed) {
        return Some(Target::Player(i));
    }
    ctx.level.entities.handle_of_id(id).map(Target::Entity)
}

/// Whether the entity/player with this id is alive in this level (vanilla isAlive).
pub fn is_alive_id(ctx: &Ctx, id: i32) -> bool {
    if let Some(p) = ctx.players.iter().find(|p| p.entity_id == id && !p.removed) {
        return p.health > 0.0;
    }
    match ctx.level.entities.handle_of_id(id) {
        Some(h) => ctx.level.entities.get(h).map(|e| e.base.is_alive_living()).unwrap_or(true),
        None => false,
    }
}

/// vanilla getDisplayName of an entity (custom name, else the type's translated name)
pub fn display_name_of(e: &EntityBase) -> Component {
    let type_id = mc_data::registries::ENTITY_TYPE.name_of(e.kind.0 as u32).unwrap_or("minecraft:pig");
    let name = name_of(e);
    // vanilla getDisplayName: getName() styled with the show_entity hover event and the UUID
    // as insertion (team formatting: scoreboard teams are not applied to entities yet)
    let u = e.uuid.as_u128();
    let uuid = [(u >> 96) as i32, (u >> 64) as i32, (u >> 32) as i32, u as i32];
    let mut c = name.clone();
    c.style.hover_event = Some(mc_protocol::text::HoverEvent::ShowEntity { id: type_id.to_owned(), uuid, name: Some(Box::new(name)) });
    c.style.insertion = Some(e.uuid.hyphenated().to_string());
    c
}

/// vanilla `Entity.getName`: the custom name, else the type name (villagers: profession name).
pub fn name_of(e: &EntityBase) -> Component {
    if let Some(crate::entity::DataValue::OptComponent(Some(c))) = e.data.get(crate::entity::data::base::CUSTOM_NAME) {
        return c.clone();
    }
    let name = mc_data::registries::ENTITY_TYPE.name_of(e.kind.0 as u32).unwrap_or("minecraft:pig");
    Component::translatable(format!("entity.{}", name.replace(':', ".")), vec![])
}

/// vanilla Player.getDisplayName (team decoration: agent C's scoreboard)
pub fn player_display_name(p: &Player) -> Component {
    Component::text(p.profile.name.clone())
}

/// A damage actor for a player.
pub fn actor_of_player(p: &Player) -> Actor {
    let weapon = p.held_item();
    Actor {
        id: p.entity_id,
        uuid: p.profile.id,
        kind: crate::entity::types::kind("minecraft:player"),
        is_player: true,
        is_living: true,
        creative: p.abilities.instabuild,
        pos: p.pos,
        y_rot: p.y_rot,
        name: player_display_name(p),
        named_weapon: custom_name_of(weapon),
        projectile: None,
    }
}

/// A damage actor for an entity.
pub fn actor_of_entity(e: &EntityBase) -> Actor {
    let weapon = e.living.as_deref().map(|l| l.main_hand().clone()).unwrap_or(crate::item::ItemStack::EMPTY);
    Actor {
        id: e.id,
        uuid: e.uuid,
        kind: e.kind,
        is_player: false,
        is_living: e.living.is_some(),
        creative: false,
        pos: e.pos,
        y_rot: e.y_rot,
        name: display_name_of(e),
        named_weapon: custom_name_of(&weapon),
        projectile: None,
    }
}

/// vanilla `entity instanceof Mob` for a damage actor (living, not a player / armor stand /
/// mannequin)
pub fn actor_is_mob(a: &Actor) -> bool {
    use crate::entity::types::kind;
    a.is_living && !a.is_player && a.kind != kind("minecraft:armor_stand") && a.kind != kind("minecraft:mannequin")
}

/// The `custom_name` of a stack (death message `.item` variants use `getDisplayName`).
fn custom_name_of(s: &crate::item::ItemStack) -> Option<Component> {
    if s.is_empty() {
        return None;
    }
    let t = s.get("minecraft:custom_name")?;
    let name = Component::from_nbt(t).ok()?;
    // vanilla ItemStack.getDisplayName: [name] with the rarity color + hover (show_item)
    Some(Component::translatable("chat.square_brackets", vec![name]))
}

/// The position of anything by target (vanilla `entity.position()`).
pub fn target_pos(ctx: &Ctx, t: Target) -> Option<Vec3> {
    match t {
        Target::Player(i) => ctx.players.get(i).map(|p| p.pos),
        Target::Entity(h) => ctx.level.entities.get(h).map(|e| e.base.pos),
    }
}

/// vanilla Entity.igniteForSeconds(seconds) on any target: `setRemainingFireTicks(max(ticks,
/// seconds × 20))` (fire-immune entities are skipped by their fire handling).
pub fn ignite_for_seconds(ctx: &mut Ctx, target: Target, seconds: f32) {
    let ticks = (seconds * 20.0) as i32;
    match target {
        Target::Player(i) => {
            let c = &mut ctx.players[i].combat;
            if c.remaining_fire_ticks < ticks {
                c.remaining_fire_ticks = ticks;
            }
        }
        Target::Entity(h) => {
            if let Some(e) = ctx.level.entities.get_mut(h)
                && e.base.remaining_fire_ticks < ticks
            {
                e.base.remaining_fire_ticks = ticks;
            }
        }
    }
}

/// vanilla LivingEntity.addEffect(effect, source) on any living target.
pub fn add_effect_to(ctx: &mut Ctx, target: Target, effect: crate::entity::effects::EffectInstance, _source: Option<i32>) -> bool {
    match target {
        Target::Player(i) => player::add_effect(&mut ctx.players[i], effect),
        Target::Entity(h) => {
            let Some(e) = ctx.level.entities.get_mut(h) else { return false };
            let kind = e.base.kind;
            let Some(st) = e.base.living.as_deref_mut() else { return false };
            let (changed, _) = st.add_effect(kind, effect.clone());
            // vanilla onEffectAdded/Updated: only player passengers get UpdateMobEffect; trackers
            // see the effect particles through the synched data
            if changed && let Some(e) = ctx.level.entities.get(h) {
                packets::effect_updated_for_passengers(ctx, &e.base, effect.effect);
            }
            changed
        }
    }
}
