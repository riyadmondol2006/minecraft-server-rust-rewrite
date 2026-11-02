//! The live game as loot/predicate code sees it: [`WorldView`] over a `Ctx`, entity snapshots of
//! players and entities, and the drop entry points other agents call.
//!
//! OWNERSHIP: agent C. Entity state is agent A's; snapshots only read it.

use std::sync::Arc;

use mc_data::BlockState;
use mc_nbt::{Compound, Tag};
use mc_protocol::types::{BlockPos, Vec3};

use super::{LootContext, LootParams, LootTable, sequences};
use crate::game::ctx::Ctx;
use crate::game::player::Player;
use crate::item::ItemStack;
use crate::predicate::entity::{DamageSourceSnapshot, EntitySnapshot, LivingSnapshot, PlayerSnapshot};
use crate::predicate::{NameSet, WorldView};

/// [`WorldView`] over one dimension of the running game.
pub struct CtxWorld<'c, 'a> {
    pub ctx: &'c Ctx<'a>,
}

fn obfuscated_seed(seed: i64) -> i64 {
    use parking_lot::Mutex;
    static CACHE: Mutex<Option<(i64, i64)>> = Mutex::new(None);
    let mut g = CACHE.lock();
    if let Some((s, h)) = *g
        && s == seed
    {
        return h;
    }
    let h = crate::game::obfuscate_seed(seed);
    *g = Some((seed, h));
    h
}

impl WorldView for CtxWorld<'_, '_> {
    fn dimension(&self) -> &str {
        &self.ctx.level.name
    }
    fn is_loaded(&self, pos: BlockPos) -> bool {
        self.ctx.is_loaded(pos)
    }
    fn block_state(&self, pos: BlockPos) -> BlockState {
        self.ctx.block_state(pos)
    }
    fn block_entity(&self, pos: BlockPos) -> Option<(String, Compound)> {
        self.ctx.level.block_entity(pos).map(|be| (be.type_name().to_owned(), be.save_full()))
    }
    /// vanilla `Level.getBiome` (`BiomeManager` fiddled zoom over the chunk's quart biomes)
    fn biome(&self, pos: BlockPos) -> Option<String> {
        let level = &*self.ctx.level;
        let seed = obfuscated_seed(self.ctx.world.seed);
        let lookup = |qx: i32, qy: i32, qz: i32| -> u16 {
            match level.chunks.get(&mc_world::ChunkPos::new(qx >> 2, qz >> 2)) {
                Some(c) => c.data.chunk.get_biome((qx & 3) as u32, qy, (qz & 3) as u32),
                None => 0,
            }
        };
        let id = mc_worldgen::material::zoom_biome(seed, pos.x, pos.y, pos.z, &lookup);
        level.biomes.get(id as usize).cloned()
    }
    /// vanilla `canSeeSky`: sky light at the maximum (mcrs: its vertical sky-light model)
    fn can_see_sky(&self, pos: BlockPos) -> bool {
        self.ctx.level.approx_sky_light(pos) >= 15
    }
    fn max_local_raw_brightness(&self, _pos: BlockPos) -> Option<i32> {
        // block light is not modelled until mc-light is integrated
        None
    }
    fn structure_with_piece_at(&self, _pos: BlockPos, _set: &NameSet) -> Option<bool> {
        None
    }
    fn is_raining(&self) -> bool {
        self.ctx.level.is_raining()
    }
    fn is_thundering(&self) -> bool {
        self.ctx.level.is_thundering()
    }
    fn clock_ticks(&self, clock: &str) -> Option<i64> {
        self.ctx.world.clocks.iter().find(|(n, _)| n == clock).map(|(_, t)| *t)
    }
    fn world_seed(&self) -> i64 {
        self.ctx.world.seed
    }
    fn score(&self, holder: &str, objective: &str) -> Option<i32> {
        crate::command::scoreboard::with(|sb| sb.get_score(holder, objective))
    }
    fn has_objective(&self, objective: &str) -> bool {
        crate::command::scoreboard::with(|sb| sb.has_objective(objective))
    }
    fn storage(&self, id: &str) -> Option<Compound> {
        crate::command::storage::get(id)
    }
    fn game_time(&self) -> i64 {
        self.ctx.world.game_time
    }
}

// ---- snapshots ------------------------------------------------------------------------------------

/// Equipment of a player (vanilla `getItemBySlot`): storage indices of `Player.inventory`.
fn player_equipment(p: &Player) -> Vec<(&'static str, ItemStack)> {
    vec![
        ("mainhand", p.held_item().clone()),
        ("offhand", p.inventory[crate::game::player::OFFHAND_SLOT].clone()),
        ("feet", p.inventory[8].clone()),
        ("legs", p.inventory[7].clone()),
        ("chest", p.inventory[6].clone()),
        ("head", p.inventory[5].clone()),
    ]
}

/// Snapshot of a player (vanilla `ServerPlayer` as predicates read it).
/// `dimension`: the player's dimension id (for the `Dimension` key of its NBT).
pub fn player_snapshot(p: &Player, dimension: &str) -> EntitySnapshot {
    let mut nbt = crate::game::inventory::player_nbt(p, dimension);
    nbt.insert("SelectedItem".into(), p.held_item().to_nbt().map(Tag::Compound).unwrap_or_else(|| Tag::Compound(Compound::new())));
    EntitySnapshot {
        type_name: "minecraft:player".into(),
        uuid: p.profile.id,
        name: p.profile.name.clone(),
        pos: p.pos,
        delta: Vec3::new(0.0, 0.0, 0.0),
        fall_distance: 0.0,
        on_ground: p.on_ground,
        on_fire: false,
        crouching: p.sneaking,
        sprinting: p.sprinting,
        swimming: false,
        in_water: None,
        tick_count: 0,
        living: Some(LivingSnapshot { is_baby: false, fall_flying: false, equipment: player_equipment(p), effects: None }),
        player: Some(PlayerSnapshot {
            game_mode: p.game_mode.name(),
            experience_level: p.experience_level,
            food: p.food,
            saturation: p.saturation,
            flying: p.abilities.flying,
        }),
        nbt: Some(nbt),
        components: Compound::new(),
        vehicle: None,
        passengers: Vec::new(),
        team: crate::command::scoreboard::with(|sb| sb.team_of(&p.profile.name)),
        sheep_sheared: None,
        cube_size: None,
    }
}

/// Snapshot of a non-player entity (its saved NBT + live base state).
pub fn entity_snapshot(e: &crate::entity::Entity) -> EntitySnapshot {
    let b = &e.base;
    let type_name = mc_data::registries::ENTITY_TYPE.name_of(b.kind.0 as u32).unwrap_or("minecraft:pig").to_owned();
    let nbt = crate::entity::persist::save(e).unwrap_or_default();
    let mut s = snapshot_from_nbt(&type_name, nbt, b.pos);
    s.uuid = b.uuid;
    s.delta = b.delta;
    s.fall_distance = b.fall_distance;
    s.on_ground = b.on_ground;
    s.on_fire = b.remaining_fire_ticks > 0;
    s.tick_count = b.tick_count;
    s
}

/// Snapshot of an entity of `type_name` from saved NBT (vanilla `saveWithoutId` layout).
pub fn snapshot_from_nbt(type_name: &str, nbt: Compound, pos: Vec3) -> EntitySnapshot {
    let kind = mc_data::EntityKind::from_name(type_name);
    // LivingEntity types are exactly those with default attributes
    let living_type = kind.is_some_and(|k| !k.properties().attributes.is_empty());
    let components = crate::predicate::entity::components_from_nbt(type_name, &nbt);
    let get_i = |k: &str| nbt.get(k).and_then(|v| v.as_i32());
    let living = living_type.then(|| LivingSnapshot {
        is_baby: get_i("Age").is_some_and(|a| a < 0) || nbt.get("IsBaby").and_then(|v| v.as_bool()).unwrap_or(false),
        fall_flying: nbt.get("FallFlying").and_then(|v| v.as_bool()).unwrap_or(false),
        equipment: equipment_from_nbt(&nbt),
        effects: None,
    });
    let fire_immune = kind.is_some_and(|k| k.properties().fire_immune);
    EntitySnapshot {
        sheep_sheared: (type_name == "minecraft:sheep").then(|| nbt.get("Sheared").and_then(|v| v.as_bool()).unwrap_or(false)),
        cube_size: matches!(type_name, "minecraft:slime" | "minecraft:magma_cube").then(|| get_i("Size").unwrap_or(0) + 1),
        type_name: type_name.to_owned(),
        uuid: nbt.get("UUID").and_then(crate::entity::persist::uuid_from_tag).unwrap_or_default(),
        name: String::new(),
        pos,
        delta: Vec3::new(0.0, 0.0, 0.0),
        fall_distance: nbt.get("fall_distance").and_then(|v| v.as_f64()).unwrap_or(0.0),
        on_ground: nbt.get("OnGround").and_then(|v| v.as_bool()).unwrap_or(false),
        // vanilla isOnFire: remainingFireTicks > 0 (fire-immune entities never burn visibly)
        on_fire: nbt.get("Fire").and_then(|v| v.as_i32()).is_some_and(|f| f > 0) && !fire_immune,
        crouching: false,
        sprinting: false,
        swimming: false,
        in_water: None,
        tick_count: 0,
        living,
        player: None,
        team: crate::command::scoreboard::with(|sb| {
            sb.team_of(&nbt.get("UUID").and_then(crate::entity::persist::uuid_from_tag).unwrap_or_default().to_string())
        }),
        nbt: Some(nbt),
        components,
        vehicle: None,
        passengers: Vec::new(),
    }
}

/// Mob equipment from saved NBT (`equipment: {mainhand: {...}, ...}`).
fn equipment_from_nbt(n: &Compound) -> Vec<(&'static str, ItemStack)> {
    let mut out = Vec::new();
    if let Some(Tag::Compound(eq)) = n.get("equipment") {
        for slot in ["mainhand", "offhand", "feet", "legs", "chest", "head", "body", "saddle"] {
            if let Some(Tag::Compound(c)) = eq.get(slot)
                && let Some(s) = ItemStack::from_nbt(c)
            {
                out.push((slot, s));
            }
        }
    }
    out
}

// ---- entry points -----------------------------------------------------------------------------------

/// Run `table` with `params`, drawing randomness like vanilla `LootContext.Builder.create`:
/// explicit non-zero seed → `LegacyRandomSource(seed)`; else the table's random sequence; else
/// the level random.
pub fn run_table(ctx: &mut Ctx, table: &LootTable, params: &LootParams, seed: i64) -> Vec<ItemStack> {
    let res = crate::item::resources::get();
    if seed != 0 {
        let mut rng = mc_worldgen::random::LegacyRandom::new(seed);
        let world = CtxWorld { ctx };
        let mut lc = LootContext::new(params, &mut rng, &world, &res);
        return table.get_random_items(&mut lc);
    }
    if let Some(key) = table.random_sequence.clone() {
        return sequences::with_sequence(&key, |rng| {
            let world = CtxWorld { ctx };
            let mut lc = LootContext::new(params, rng, &world, &res);
            table.get_random_items(&mut lc)
        });
    }
    let mut rng = std::mem::replace(&mut ctx.level.random, mc_worldgen::random::LegacyRandom::new(0));
    let out = {
        let world = CtxWorld { ctx };
        let mut lc = LootContext::new(params, &mut rng, &world, &res);
        table.get_random_items(&mut lc)
    };
    ctx.level.random = rng;
    out
}

/// Test a loot condition (vanilla `LootItemCondition.test` with a `LootContext` built from
/// `params` and the level random), e.g. for `execute if predicate` and selector `predicate=`.
pub fn test_condition(ctx: &mut Ctx, cond: &super::condition::Condition, params: &LootParams) -> bool {
    let res = crate::item::resources::get();
    let mut rng = std::mem::replace(&mut ctx.level.random, mc_worldgen::random::LegacyRandom::new(0));
    let out = {
        let world = CtxWorld { ctx };
        let mut lc = LootContext::new(params, &mut rng, &world, &res);
        cond.test(&mut lc)
    };
    ctx.level.random = rng;
    out
}

/// The loot table of a block (vanilla `BlockBehaviour.getLootTable()`; `None` = no drops).
pub fn block_loot_table(state: BlockState) -> Option<String> {
    super::block_tables::loot_table_of(state.block())
}

/// vanilla `Block.getDrops(state, level, pos, blockEntity, breaker, tool)` (+ `EXPLOSION_RADIUS`
/// for explosions that decay drops). Call **before** the block entity is removed, or pass it via
/// [`block_drops_with`].
pub fn block_drops(
    ctx: &mut Ctx,
    pos: BlockPos,
    state: BlockState,
    tool: &ItemStack,
    breaker: Option<usize>,
    explosion_radius: Option<f32>,
) -> Vec<ItemStack> {
    let be = ctx.level.block_entity(pos).map(|b| (b.type_name().to_owned(), b.save_full()));
    block_drops_with(ctx, pos, state, be, tool, breaker, explosion_radius)
}

/// [`block_drops`] with an explicit block entity (type name + full NBT).
#[allow(clippy::too_many_arguments)]
pub fn block_drops_with(
    ctx: &mut Ctx,
    pos: BlockPos,
    state: BlockState,
    be: Option<(String, Compound)>,
    tool: &ItemStack,
    breaker: Option<usize>,
    explosion_radius: Option<f32>,
) -> Vec<ItemStack> {
    let Some(table_id) = block_loot_table(state) else { return Vec::new() };
    let res = crate::item::resources::get();
    let Some(table) = res.loot.tables.get(&table_id).cloned() else { return Vec::new() };
    let mut params = LootParams {
        origin: Some(Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5)),
        tool: Some(tool.clone()),
        block_state: Some(state),
        explosion_radius,
        this_entity: breaker.map(|i| Arc::new(player_snapshot(&ctx.players[i], &ctx.level.name))),
        ..Default::default()
    };
    if let Some((ty, nbt)) = &be {
        // vanilla DecoratedPotBlock / ShulkerBoxBlock.getDrops dynamic drops
        if ty == "minecraft:decorated_pot" {
            params.dynamic_drops.insert("minecraft:sherds".into(), pot_sherds(nbt));
        }
        if ty == "minecraft:shulker_box" {
            params.dynamic_drops.insert("minecraft:contents".into(), container_items(nbt, 27));
        }
    }
    params.block_entity = be;
    run_table(ctx, &table, &params, 0)
}

/// vanilla `Block.dropFromBlockInteractLootTable` (`BLOCK_INTERACT` params: block state, origin
/// at the block centre, optional block entity, interacting entity and tool) → the items (the
/// caller pops them).
pub fn block_interact_drops(
    ctx: &mut Ctx,
    table_id: &str,
    pos: BlockPos,
    state: BlockState,
    tool: &ItemStack,
    player: Option<usize>,
) -> Vec<ItemStack> {
    let res = crate::item::resources::get();
    let Some(table) = res.loot.tables.get(&mc_registry::qualified(table_id)).cloned() else { return Vec::new() };
    let be = ctx.level.block_entity(pos).map(|b| (b.type_name().to_owned(), b.save_full()));
    let params = LootParams {
        origin: Some(Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5)),
        tool: (!tool.is_empty()).then(|| tool.clone()),
        block_state: Some(state),
        block_entity: be,
        interacting_entity: player.map(|i| Arc::new(player_snapshot(&ctx.players[i], &ctx.level.name))),
        ..Default::default()
    };
    run_table(ctx, &table, &params, 0)
}

/// vanilla `DecoratedPotBlock.getDrops` dynamic `minecraft:sherds`: the present sides of the
/// `sherds` `PotDecorations` ({back, left, right, front} item templates), in the order left,
/// back, front, right.
fn pot_sherds(nbt: &Compound) -> Vec<ItemStack> {
    let Some(Tag::Compound(d)) = nbt.get("sherds") else { return Vec::new() };
    let side = |k: &str| -> Option<ItemStack> {
        match d.get(k)? {
            Tag::String(id) => ItemStack::of(&mc_registry::qualified(id), 1),
            Tag::Compound(c) => {
                let mut c = c.clone();
                c.insert("count".into(), Tag::Int(c.get("count").and_then(|v| v.as_i32()).unwrap_or(1)));
                ItemStack::from_nbt(&c)
            }
            _ => None,
        }
    };
    ["left", "back", "front", "right"].into_iter().filter_map(side).collect()
}

fn container_items(nbt: &Compound, size: usize) -> Vec<ItemStack> {
    let mut v = vec![ItemStack::EMPTY; size];
    if let Some(Tag::List(mc_nbt::List::Compound(items))) = nbt.get("Items") {
        for e in items {
            let slot = e.get("Slot").and_then(|s| s.as_i32()).unwrap_or(-1) & 255;
            if (slot as usize) < size
                && let Some(s) = ItemStack::from_nbt(e)
            {
                v[slot as usize] = s;
            }
        }
    }
    v
}

/// What killed an entity (vanilla `DamageSource` + the attacker context of
/// `LivingEntity.dropFromLootTable`).
#[derive(Clone, Debug, Default)]
pub struct DeathContext {
    pub damage: DamageSourceSnapshot,
    /// vanilla `lastHurtByPlayer` (within its memory time)
    pub last_damage_player: Option<EntitySnapshot>,
    pub luck: f32,
}

/// vanilla `LivingEntity.dropFromLootTable(level, source, playerKilled)`: the entity's
/// `getLootTable()` (`table`) with its `DeathLootTableSeed` (`seed`, 0 = random sequence).
pub fn entity_drops(ctx: &mut Ctx, entity: EntitySnapshot, table: &str, seed: i64, death: DeathContext) -> Vec<ItemStack> {
    let res = crate::item::resources::get();
    let Some(t) = res.loot.tables.get(table).cloned() else { return Vec::new() };
    let origin = entity.pos;
    let params = LootParams {
        origin: Some(origin),
        this_entity: Some(Arc::new(entity)),
        attacking_entity: death.damage.causing.as_deref().cloned().map(Arc::new),
        direct_attacking_entity: death.damage.direct.as_deref().cloned().map(Arc::new),
        last_damage_player: death.last_damage_player.map(Arc::new),
        luck: death.luck,
        damage_source: Some(death.damage),
        ..Default::default()
    };
    run_table(ctx, &t, &params, seed)
}

/// vanilla `RandomizableContainer.unpackLootTable(player)`: if the container at `pos` still
/// has a `LootTable`, remove it and fill the container (CHEST params, the stored seed).
/// Returns whether a table was unpacked.
pub fn unpack_container(ctx: &mut Ctx, pos: BlockPos, player: Option<usize>) -> bool {
    let Some(be) = ctx.level.block_entity_mut(pos) else { return false };
    let Some(Tag::String(table_id)) = be.raw.get("LootTable").cloned() else { return false };
    let seed = be.raw.get("LootTableSeed").and_then(|s| s.as_i64()).unwrap_or(0);
    // vanilla setLootTable(null): the keys disappear before filling
    be.raw.shift_remove("LootTable");
    be.raw.shift_remove("LootTableSeed");
    let table_id = mc_registry::qualified(&table_id);
    let res = crate::item::resources::get();
    let Some(table) = res.loot.tables.get(&table_id).cloned() else {
        tracing::warn!("container at {pos:?} references unknown loot table {table_id}");
        ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
        return false;
    };
    let mut params =
        LootParams { origin: Some(Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5)), ..Default::default() };
    if let Some(i) = player {
        params.this_entity = Some(Arc::new(player_snapshot(&ctx.players[i], &ctx.level.name)));
        // vanilla player.getLuck() = LUCK attribute (base 0; effects/items not modelled)
        params.luck = 0.0;
    }
    let mut items: Vec<ItemStack> = match ctx.level.block_entity_mut(pos).and_then(|b| b.logic.container()) {
        Some(c) => std::mem::take(c),
        None => return false,
    };
    fill_with(ctx, &table, &params, seed, &mut items);
    if let Some(c) = ctx.level.block_entity_mut(pos).and_then(|b| b.logic.container()) {
        *c = items;
    }
    ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
    true
}

/// vanilla `LootTable.fill(container, params, seed)` with vanilla randomness selection.
pub fn fill_with(ctx: &mut Ctx, table: &LootTable, params: &LootParams, seed: i64, items: &mut [ItemStack]) {
    let res = crate::item::resources::get();
    if seed != 0 {
        let mut rng = mc_worldgen::random::LegacyRandom::new(seed);
        let world = CtxWorld { ctx };
        let mut lc = LootContext::new(params, &mut rng, &world, &res);
        table.fill(&mut lc, items);
        return;
    }
    if let Some(key) = table.random_sequence.clone() {
        sequences::with_sequence(&key, |rng| {
            let world = CtxWorld { ctx };
            let mut lc = LootContext::new(params, rng, &world, &res);
            table.fill(&mut lc, items);
        });
        return;
    }
    let mut rng = std::mem::replace(&mut ctx.level.random, mc_worldgen::random::LegacyRandom::new(0));
    {
        let world = CtxWorld { ctx };
        let mut lc = LootContext::new(params, &mut rng, &world, &res);
        table.fill(&mut lc, items);
    }
    ctx.level.random = rng;
}
