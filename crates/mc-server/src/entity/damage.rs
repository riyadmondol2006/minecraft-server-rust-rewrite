//! vanilla damage: `DamageType` (data-driven registry), `DamageTypeTags`, `DamageSource`,
//! `DamageSources` factories, `CombatTracker` (death messages) and `FallLocation`.
//!
//! Damage types and their tags are read from the loaded data pack (`minecraft:damage_type`
//! registry JSON + `tags/damage_type`), so custom data packs are honoured. Without installed
//! game data (unit tests) a type still works but has no tags and exhaustion 0.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use std::collections::HashMap;
use std::sync::OnceLock;

use mc_protocol::Component;
use mc_protocol::types::Vec3;

/// vanilla DamageScaling
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scaling {
    Never,
    WhenCausedByLivingNonPlayer,
    Always,
}

/// vanilla DeathMessageType
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeathMessageType {
    Default,
    FallVariants,
    IntentionalGameDesign,
}

/// One `minecraft:damage_type` entry.
#[derive(Clone, Debug)]
pub struct DamageType {
    pub name: String,
    /// network id (registry order)
    pub id: i32,
    pub msg_id: String,
    pub scaling: Scaling,
    pub exhaustion: f32,
    pub effects: String,
    pub death_message_type: DeathMessageType,
    pub tags: u64,
}

/// The damage type tags vanilla code tests (`DamageTypeTags`), as bit indices.
pub mod tag {
    pub const IS_FIRE: u32 = 0;
    pub const BYPASSES_ARMOR: u32 = 1;
    pub const BYPASSES_INVULNERABILITY: u32 = 2;
    pub const BYPASSES_COOLDOWN: u32 = 3;
    pub const BYPASSES_EFFECTS: u32 = 4;
    pub const BYPASSES_RESISTANCE: u32 = 5;
    pub const BYPASSES_ENCHANTMENTS: u32 = 6;
    pub const BYPASSES_SHIELD: u32 = 7;
    pub const IS_FREEZING: u32 = 8;
    pub const DAMAGES_HELMET: u32 = 9;
    pub const NO_IMPACT: u32 = 10;
    pub const NO_KNOCKBACK: u32 = 11;
    pub const NO_ANGER: u32 = 12;
    pub const IS_FALL: u32 = 13;
    pub const ALWAYS_MOST_SIGNIFICANT_FALL: u32 = 14;
    pub const IS_DROWNING: u32 = 15;
    pub const IS_EXPLOSION: u32 = 16;
    pub const IS_PROJECTILE: u32 = 17;
    pub const IS_PLAYER_ATTACK: u32 = 18;
    pub const IS_LIGHTNING: u32 = 19;
    pub const WITCH_RESISTANT_TO: u32 = 20;
    pub const WITHER_IMMUNE_TO: u32 = 21;
    pub const PANIC_CAUSES: u32 = 22;
    pub const PANIC_ENVIRONMENTAL_CAUSES: u32 = 23;
    pub const BURN_FROM_STEPPING: u32 = 24;
    pub const AVOIDS_GUARDIAN_THORNS: u32 = 25;
    pub const ALWAYS_TRIGGERS_SILVERFISH: u32 = 26;
    pub const ALWAYS_HURTS_ENDER_DRAGONS: u32 = 27;
    pub const CAN_BREAK_ARMOR_STAND: u32 = 28;
    pub const ALWAYS_KILLS_ARMOR_STANDS: u32 = 29;
    pub const BURNS_ARMOR_STANDS: u32 = 30;
    pub const IGNITES_ARMOR_STANDS: u32 = 31;
    pub const BYPASSES_WOLF_ARMOR: u32 = 32;
    pub const NO_WOLF_RETALIATION: u32 = 33;
    pub const MACE_SMASH: u32 = 34;
    pub const SULFUR_CUBE_WITH_BLOCK_IMMUNE_TO: u32 = 35;

    pub const NAMES: [&str; 36] = [
        "minecraft:is_fire",
        "minecraft:bypasses_armor",
        "minecraft:bypasses_invulnerability",
        "minecraft:bypasses_cooldown",
        "minecraft:bypasses_effects",
        "minecraft:bypasses_resistance",
        "minecraft:bypasses_enchantments",
        "minecraft:bypasses_shield",
        "minecraft:is_freezing",
        "minecraft:damages_helmet",
        "minecraft:no_impact",
        "minecraft:no_knockback",
        "minecraft:no_anger",
        "minecraft:is_fall",
        "minecraft:always_most_significant_fall",
        "minecraft:is_drowning",
        "minecraft:is_explosion",
        "minecraft:is_projectile",
        "minecraft:is_player_attack",
        "minecraft:is_lightning",
        "minecraft:witch_resistant_to",
        "minecraft:wither_immune_to",
        "minecraft:panic_causes",
        "minecraft:panic_environmental_causes",
        "minecraft:burn_from_stepping",
        "minecraft:avoids_guardian_thorns",
        "minecraft:always_triggers_silverfish",
        "minecraft:always_hurts_ender_dragons",
        "minecraft:can_break_armor_stand",
        "minecraft:always_kills_armor_stands",
        "minecraft:burns_armor_stands",
        "minecraft:ignites_armor_stands",
        "minecraft:bypasses_wolf_armor",
        "minecraft:no_wolf_retaliation",
        "minecraft:mace_smash",
        "minecraft:sulfur_cube_with_block_immune_to",
    ];
}

struct Table {
    types: Vec<DamageType>,
    by_name: HashMap<String, usize>,
}

static TABLE: OnceLock<Table> = OnceLock::new();

fn table() -> &'static Table {
    TABLE.get_or_init(|| match crate::data::installed() {
        Some(d) => build(d),
        None => Table { types: Vec::new(), by_name: HashMap::new() },
    })
}

fn build(d: &crate::data::GameData) -> Table {
    const REG: &str = "minecraft:damage_type";
    let mut names: Vec<(i32, String)> = Vec::new();
    for n in d.registries.entry_names(REG).unwrap_or_default() {
        if let Some(id) = d.id(REG, n) {
            names.push((id, n.to_owned()));
        }
    }
    names.sort();
    let tags = d.registries.all_tags().get(REG);
    let mut types = Vec::with_capacity(names.len());
    for (id, name) in names {
        let j = d.registries.get_json(REG, &name);
        let s = |k: &str| j.and_then(|j| j.get(k)).and_then(|v| v.as_str()).unwrap_or("").to_owned();
        let scaling = match s("scaling").as_str() {
            "never" => Scaling::Never,
            "always" => Scaling::Always,
            _ => Scaling::WhenCausedByLivingNonPlayer,
        };
        let dmt = match s("death_message_type").as_str() {
            "fall_variants" => DeathMessageType::FallVariants,
            "intentional_game_design" => DeathMessageType::IntentionalGameDesign,
            _ => DeathMessageType::Default,
        };
        let mut bits = 0u64;
        if let Some(t) = tags {
            for (i, tn) in tag::NAMES.iter().enumerate() {
                if t.get(*tn).is_some_and(|v| v.contains(&(id as u32))) {
                    bits |= 1 << i;
                }
            }
        }
        let effects = match s("effects").as_str() {
            "" => "hurt".to_owned(),
            e => e.to_owned(),
        };
        types.push(DamageType {
            name: name.clone(),
            id,
            msg_id: s("message_id"),
            scaling,
            exhaustion: j.and_then(|j| j.get("exhaustion")).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
            effects,
            death_message_type: dmt,
            tags: bits,
        });
    }
    let by_name = types.iter().enumerate().map(|(i, t)| (t.name.clone(), i)).collect();
    Table { types, by_name }
}

/// A damage type by registry name (`minecraft:fall`). Unknown names (or no data) give a
/// tag-less placeholder with id -1 that is logged.
pub fn damage_type(name: &str) -> DamageType {
    let t = table();
    let q = mc_registry::qualified(name);
    match t.by_name.get(&q) {
        Some(&i) => t.types[i].clone(),
        None => {
            if !t.types.is_empty() {
                tracing::warn!("unknown damage type {q}");
            }
            DamageType {
                name: q.clone(),
                id: -1,
                msg_id: q.trim_start_matches("minecraft:").to_owned(),
                scaling: Scaling::WhenCausedByLivingNonPlayer,
                exhaustion: 0.0,
                effects: "hurt".into(),
                death_message_type: DeathMessageType::Default,
                tags: 0,
            }
        }
    }
}

pub fn damage_type_names() -> Vec<String> {
    table().types.iter().map(|t| t.name.clone()).collect()
}

/// Who caused or dealt damage (snapshot of vanilla's entity reference at source creation).
#[derive(Clone, Debug)]
pub struct Actor {
    pub id: i32,
    pub uuid: uuid::Uuid,
    pub kind: mc_data::EntityKind,
    pub is_player: bool,
    pub is_living: bool,
    /// player with abilities.instabuild (vanilla isCreativePlayer)
    pub creative: bool,
    pub pos: Vec3,
    pub y_rot: f32,
    /// vanilla getDisplayName
    pub name: Component,
    /// custom-named main-hand item of a living causing entity (death message `.item` variants)
    pub named_weapon: Option<Component>,
    /// a projectile direct entity: its motion at hit time and pierce level (vanilla
    /// `Projectile.calculateHorizontalHurtKnockbackDirection`, shield bypass of piercing arrows)
    pub projectile: Option<ProjectileInfo>,
}

/// The projectile part of a damage [`Actor`].
#[derive(Clone, Copy, Debug)]
pub struct ProjectileInfo {
    pub delta: Vec3,
    pub pierce_level: u8,
    pub is_arrow: bool,
}

/// vanilla DamageSource.
#[derive(Clone, Debug)]
pub struct DamageSource {
    pub ty: DamageType,
    pub causing: Option<Actor>,
    pub direct: Option<Actor>,
    pub position: Option<Vec3>,
}

impl DamageSource {
    pub fn of(name: &str) -> DamageSource {
        DamageSource { ty: damage_type(name), causing: None, direct: None, position: None }
    }
    /// vanilla `new DamageSource(type, causingEntity)` (direct = causing)
    pub fn by(name: &str, who: Actor) -> DamageSource {
        DamageSource { ty: damage_type(name), causing: Some(who.clone()), direct: Some(who), position: None }
    }
    /// vanilla `new DamageSource(type, directEntity, causingEntity)`
    pub fn indirect(name: &str, direct: Actor, causing: Option<Actor>) -> DamageSource {
        DamageSource { ty: damage_type(name), causing, direct: Some(direct), position: None }
    }
    pub fn at(name: &str, pos: Vec3) -> DamageSource {
        DamageSource { ty: damage_type(name), causing: None, direct: None, position: Some(pos) }
    }
    pub fn is(&self, t: u32) -> bool {
        self.ty.tags & (1 << t) != 0
    }
    /// vanilla dealDefaultKnockback direction for a victim at `pos`: the reversed horizontal
    /// motion of a projectile direct entity, else towards the source position.
    pub fn knockback_dir(&self, pos: Vec3) -> (f64, f64) {
        if let Some(pr) = self.direct.as_ref().and_then(|d| d.projectile) {
            return (-pr.delta.x, -pr.delta.z);
        }
        match self.source_position() {
            Some(p) => (p.x - pos.x, p.z - pos.z),
            None => (0.0, 0.0),
        }
    }
    pub fn is_type(&self, name: &str) -> bool {
        self.ty.name == mc_registry::qualified(name)
    }
    /// vanilla getFoodExhaustion
    pub fn food_exhaustion(&self) -> f32 {
        self.ty.exhaustion
    }
    /// vanilla isDirect
    pub fn is_direct(&self) -> bool {
        self.causing.as_ref().map(|a| a.id) == self.direct.as_ref().map(|a| a.id)
    }
    /// vanilla scalesWithDifficulty
    pub fn scales_with_difficulty(&self) -> bool {
        match self.ty.scaling {
            Scaling::Never => false,
            Scaling::WhenCausedByLivingNonPlayer => self.causing.as_ref().is_some_and(|c| c.is_living && !c.is_player),
            Scaling::Always => true,
        }
    }
    /// vanilla isCreativePlayer
    pub fn is_creative_player(&self) -> bool {
        self.causing.as_ref().is_some_and(|c| c.is_player && c.creative)
    }
    /// vanilla getSourcePosition
    pub fn source_position(&self) -> Option<Vec3> {
        self.position.or_else(|| self.direct.as_ref().map(|d| d.pos))
    }
    pub fn causing_id(&self) -> Option<i32> {
        self.causing.as_ref().map(|a| a.id)
    }
    pub fn direct_id(&self) -> Option<i32> {
        self.direct.as_ref().map(|a| a.id)
    }
    /// vanilla getLocalizedDeathMessage(victim)
    pub fn death_message(&self, victim: Component, kill_credit: Option<&Component>) -> Component {
        let key = format!("death.attack.{}", self.ty.msg_id);
        if self.causing.is_some() || self.direct.is_some() {
            let name = self.causing.as_ref().or(self.direct.as_ref()).map(|a| a.name.clone()).unwrap_or_else(|| Component::text(""));
            if let Some(item) = self.causing.as_ref().and_then(|c| c.named_weapon.clone()) {
                return Component::translatable(format!("{key}.item"), vec![victim, name, item]);
            }
            return Component::translatable(key, vec![victim, name]);
        }
        if let Some(k) = kill_credit {
            return Component::translatable(format!("{key}.player"), vec![victim, k.clone()]);
        }
        Component::translatable(key, vec![victim])
    }
}

/// vanilla FallLocation ids.
pub fn fall_location_for_block(state: mc_data::BlockState) -> &'static str {
    let n = state.block().name();
    if n == "minecraft:ladder" || crate::block::tags::state_has(state, "minecraft:trapdoors") {
        "ladder"
    } else if n == "minecraft:vine" {
        "vines"
    } else if n == "minecraft:weeping_vines" || n == "minecraft:weeping_vines_plant" {
        "weeping_vines"
    } else if n == "minecraft:twisting_vines" || n == "minecraft:twisting_vines_plant" {
        "twisting_vines"
    } else if n == "minecraft:scaffolding" {
        "scaffolding"
    } else {
        "other_climbable"
    }
}

/// vanilla CombatEntry
#[derive(Clone, Debug)]
pub struct CombatEntry {
    pub source: DamageSource,
    pub damage: f32,
    pub fall_location: Option<&'static str>,
    pub fall_distance: f32,
}

/// vanilla CombatTracker (the entity's tick count is passed in; `on_enter`/`on_leave` results
/// tell players to send the combat packets).
#[derive(Clone, Debug, Default)]
pub struct CombatTracker {
    pub entries: Vec<CombatEntry>,
    last_damage_time: i32,
    combat_start_time: i32,
    combat_end_time: i32,
    pub in_combat: bool,
    taking_damage: bool,
}

/// What `record_damage` / `recheck_status` changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CombatChange {
    None,
    Entered,
    Left,
}

impl CombatTracker {
    /// vanilla recordDamage (entries are bounded: vanilla clears them after 100/300 ticks)
    pub fn record_damage(&mut self, tick_count: i32, alive: bool, e: CombatEntry) -> CombatChange {
        let left = self.recheck_status(tick_count, alive);
        let enters = e.source.causing.as_ref().is_some_and(|c| c.is_living);
        if self.entries.len() >= 4096 {
            self.entries.remove(0);
        }
        self.entries.push(e);
        self.last_damage_time = tick_count;
        self.taking_damage = true;
        if !self.in_combat && alive && enters {
            self.in_combat = true;
            self.combat_start_time = tick_count;
            self.combat_end_time = tick_count;
            return CombatChange::Entered;
        }
        left
    }
    /// vanilla recheckStatus
    pub fn recheck_status(&mut self, tick_count: i32, alive: bool) -> CombatChange {
        let reset = if self.in_combat { 300 } else { 100 };
        if self.taking_damage && (!alive || tick_count - self.last_damage_time > reset) {
            let was = self.in_combat;
            self.taking_damage = false;
            self.in_combat = false;
            self.combat_end_time = tick_count;
            self.entries.clear();
            if was {
                return CombatChange::Left;
            }
        }
        CombatChange::None
    }
    /// vanilla getCombatDuration
    pub fn combat_duration(&self, tick_count: i32) -> i32 {
        if self.in_combat { tick_count - self.combat_start_time } else { self.combat_end_time - self.combat_start_time }
    }
    fn most_significant_fall(&self) -> Option<&CombatEntry> {
        let mut result: Option<&CombatEntry> = None;
        let mut alternative: Option<&CombatEntry> = None;
        let mut alt_damage = 0.0f32;
        let mut best_fall = 0.0f32;
        for (i, entry) in self.entries.iter().enumerate() {
            let previous = if i > 0 { self.entries.get(i - 1) } else { None };
            let fake = entry.source.is(tag::ALWAYS_MOST_SIGNIFICANT_FALL);
            let fd = if fake { f32::MAX } else { entry.fall_distance };
            if (entry.source.is(tag::IS_FALL) || fake) && fd > 0.0 && (result.is_none() || fd > best_fall) {
                result = if i > 0 { previous } else { Some(entry) };
                best_fall = fd;
            }
            if entry.fall_location.is_some() && (alternative.is_none() || entry.damage > alt_damage) {
                alternative = Some(entry);
                alt_damage = entry.damage;
            }
        }
        if best_fall > 5.0 && result.is_some() {
            return result;
        }
        if alt_damage > 5.0 && alternative.is_some() {
            return alternative;
        }
        None
    }
    /// vanilla getDeathMessage. `kill_credit` = display name of `getKillCredit()`.
    pub fn death_message(&self, victim: Component, kill_credit: Option<&Component>) -> Component {
        let Some(killing) = self.entries.last() else {
            return Component::translatable("death.attack.generic", vec![victim]);
        };
        let src = &killing.source;
        let knock_off = self.most_significant_fall();
        match (src.ty.death_message_type, knock_off) {
            (DeathMessageType::FallVariants, Some(k)) => self.fall_message(k, src.causing.as_ref(), victim),
            (DeathMessageType::IntentionalGameDesign, _) => {
                let key = format!("death.attack.{}", src.ty.msg_id);
                // vanilla ComponentUtils.wrapInSquareBrackets + INTENTIONAL_GAME_DESIGN_STYLE
                let link = Component::translatable(format!("{key}.link"), vec![]);
                let wrapped = Component::translatable("chat.square_brackets", vec![link])
                    .click(mc_protocol::text::ClickEvent::OpenUrl("https://bugs.mojang.com/browse/MCPE-28723".into()))
                    .hover_text(Component::text("MCPE-28723"));
                Component::translatable(format!("{key}.message"), vec![victim, wrapped])
            }
            _ => src.death_message(victim, kill_credit),
        }
    }
    fn fall_message(&self, knock_off: &CombatEntry, killer: Option<&Actor>, victim: Component) -> Component {
        let ks = &knock_off.source;
        if ks.is(tag::IS_FALL) || ks.is(tag::ALWAYS_MOST_SIGNIFICANT_FALL) {
            let loc = knock_off.fall_location.unwrap_or("generic");
            return Component::translatable(format!("death.fell.accident.{loc}"), vec![victim]);
        }
        let killer_name = killer.map(|k| k.name.clone());
        let attacker = ks.causing.as_ref();
        let attacker_name = attacker.map(|a| a.name.clone());
        let assisted = |who: &Actor, name: Component, with_item: &str, without: &str, victim: Component| match &who.named_weapon {
            Some(item) => Component::translatable(with_item, vec![victim, name, item.clone()]),
            None => Component::translatable(without, vec![victim, name]),
        };
        if let (Some(a), Some(an)) = (attacker, attacker_name.clone())
            && Some(&an) != killer_name.as_ref()
        {
            return assisted(a, an, "death.fell.assist.item", "death.fell.assist", victim);
        }
        if let (Some(k), Some(kn)) = (killer, killer_name) {
            return assisted(k, kn, "death.fell.finish.item", "death.fell.finish", victim);
        }
        Component::translatable("death.fell.killer", vec![victim])
    }
}
