//! Furnace-family cooking logic (vanilla `AbstractFurnaceBlockEntity.serverTick`, `canBurn`,
//! `burn`, `consumeFuel`, `getBurnDuration`/`getSpeedMultiplier` over the 26.3
//! `minecraft:cooking_fuel` component, `getTotalCookTime`, recipe XP).
//!
//! Data-level: the block entity (agent B) owns the three slots and the timers, calls
//! [`server_tick`] once per tick and applies the returned effects (lit state, `setChanged`,
//! dropped fuel remainders, recipe used for XP).
//!
//! OWNERSHIP: agent C.

use std::sync::Arc;

use mc_data::BlockState;
use mc_nbt::{Compound, Tag};
use mc_protocol::types::{BlockPos, Vec3};

use super::{CookingKind, RecipeKind};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;
use crate::loot::number::{FloatProvider, IntProvider};
use crate::loot::{Holder, LootContext, LootParams};

/// The furnace timers (vanilla `litTimeRemaining`, `litTotalTime`, `cookingTimer`,
/// `cookingTotalTime`, `speedMultiplier`; NBT `lit_time_remaining`, `lit_total_time`,
/// `cooking_time_spent`, `cooking_total_time`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FurnaceState {
    pub lit_time_remaining: i32,
    pub lit_total_time: i32,
    pub cooking_timer: i32,
    pub cooking_total_time: i32,
    pub speed_multiplier: f32,
}

impl Default for FurnaceState {
    fn default() -> Self {
        FurnaceState { lit_time_remaining: 0, lit_total_time: 0, cooking_timer: 0, cooking_total_time: 0, speed_multiplier: 1.0 }
    }
}

/// What one tick changed (for the block entity to apply).
#[derive(Debug, Default)]
pub struct TickResult {
    /// vanilla `changed` → `setChanged`
    pub changed: bool,
    /// `Some(lit)` when the `LIT` property must change (`setBlockAndUpdate`)
    pub lit: Option<bool>,
    /// recipe that completed this tick (vanilla `setRecipeUsed` → XP on take)
    pub recipe_used: Option<String>,
    /// fuel remainders to drop at the block (vanilla `Containers.dropItemStack`)
    pub drops: Vec<ItemStack>,
}

/// (burn time, speed multiplier) provider holders of a `minecraft:cooking_fuel` component
type FuelHolders = (Option<Holder<IntProvider>>, Option<Holder<FloatProvider>>);

/// The `minecraft:cooking_fuel` component of `fuel`.
fn cooking_fuel(fuel: &ItemStack) -> Option<FuelHolders> {
    let tag = fuel.component("minecraft:cooking_fuel")?;
    let json = crate::item::json_nbt::nbt_to_json(&tag);
    let res = crate::item::resources::get();
    let tags = crate::predicate::Tags::from_resources(&res);
    let burn = json.get("burn_time").and_then(|v| IntProvider::parse_holder(v, &tags).ok());
    let speed = json.get("speed_multiplier").and_then(|v| FloatProvider::parse_holder(v, &tags).ok());
    Some((burn, speed))
}

/// vanilla `BaseContainerBlockEntity.getLootContext` params (block state, origin at the center)
pub(crate) fn params(pos: BlockPos, state: BlockState, be: Option<(String, Compound)>) -> LootParams {
    LootParams {
        origin: Some(Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5)),
        block_state: Some(state),
        block_entity: be,
        ..Default::default()
    }
}

/// Evaluate with the level random (vanilla `LootContext.Builder.create(Optional.empty())`).
pub(crate) fn with_context<R>(ctx: &mut Ctx, p: &LootParams, f: impl FnOnce(&mut LootContext) -> R) -> R {
    let res = crate::item::resources::get();
    let mut rng = std::mem::replace(&mut ctx.level.random, mc_worldgen::random::LegacyRandom::new(0));
    let out = {
        let world = crate::loot::world::CtxWorld { ctx };
        let mut lc = LootContext::new(p, &mut rng, &world, &res);
        f(&mut lc)
    };
    ctx.level.random = rng;
    out
}

/// vanilla `getBurnDuration` (0 for non-fuel)
pub fn burn_duration(ctx: &mut Ctx, pos: BlockPos, state: BlockState, fuel: &ItemStack) -> i32 {
    let Some((Some(h), _)) = cooking_fuel(fuel) else { return 0 };
    let be = ctx.level.block_entity(pos).map(|b| (b.type_name().to_owned(), b.save_full()));
    let p = params(pos, state, be);
    with_context(ctx, &p, |lc| lc.int_provider(&h).map(|ip: Arc<IntProvider>| ip.get_int(lc)).unwrap_or(0))
}

/// vanilla `getSpeedMultiplier` (1 when absent)
pub fn speed_multiplier(ctx: &mut Ctx, pos: BlockPos, state: BlockState, fuel: &ItemStack) -> f32 {
    let Some((_, Some(h))) = cooking_fuel(fuel) else { return 1.0 };
    let be = ctx.level.block_entity(pos).map(|b| (b.type_name().to_owned(), b.save_full()));
    let p = params(pos, state, be);
    with_context(ctx, &p, |lc| lc.float_provider(&h).map(|fp: Arc<FloatProvider>| fp.get_float(lc)).unwrap_or(1.0))
}

/// vanilla `AbstractFurnaceBlockEntity.canPlaceItem` for the fuel slot
pub fn is_fuel_slot_item(s: &ItemStack, current_fuel: &ItemStack) -> bool {
    s.has_component("minecraft:cooking_fuel") || (s.is("minecraft:bucket") && !current_fuel.is("minecraft:bucket"))
}

/// vanilla `getTotalCookTime(recipe, entity)`: `ceil(cookingTime / speed)` when speed > 0
fn total_cook_time(cooking_time: i32, speed: f32) -> i32 {
    if speed > 0.0 { (cooking_time as f32 / speed).ceil() as i32 } else { cooking_time }
}

/// vanilla `getTotalCookTime(level, entity)` (200 without a recipe), used when the ingredient
/// slot changes.
pub fn total_cook_time_for(kind: CookingKind, ingredient: &ItemStack, st: &FurnaceState) -> i32 {
    let res = crate::item::resources::get();
    match res.recipes.cooking_recipe_for(kind, ingredient, None).map(|r| &r.kind) {
        Some(RecipeKind::Cooking { cooking_time, .. }) => total_cook_time(*cooking_time, st.speed_multiplier),
        _ => 200,
    }
}

/// vanilla `canBurn`
fn can_burn(items: &[ItemStack; 3], max_stack: i32, result: &ItemStack) -> bool {
    let out = &items[2];
    if out.is_empty() {
        return true;
    }
    if !crate::item::same_item_same_components(out, result) {
        return false;
    }
    let count = out.get_count() + result.count;
    count <= max_stack.min(result.max_stack_size())
}

/// vanilla `burn`
fn burn(items: &mut [ItemStack; 3], result: &ItemStack) {
    if items[2].is_empty() {
        items[2] = result.clone();
    } else {
        let n = result.get_count();
        items[2].grow(n);
    }
    if items[0].is("minecraft:wet_sponge") && !items[1].is_empty() && items[1].is("minecraft:bucket") {
        items[1] = ItemStack::new(mc_data::registries::ITEM.id_of("minecraft:water_bucket").unwrap_or(0) as i32, 1);
    }
    items[0].shrink(1);
}

/// vanilla `consumeFuel` (the remainder replaces an emptied fuel stack, else it is dropped)
fn consume_fuel(items: &mut [ItemStack; 3], drops: &mut Vec<ItemStack>) {
    let name = mc_data::registries::ITEM.name_of(items[1].item as u32).unwrap_or("minecraft:air");
    let remainder = super::crafting_remainder(name)
        .and_then(|n| mc_data::registries::ITEM.id_of(n))
        .map(|id| ItemStack::new(id as i32, 1));
    items[1].shrink(1);
    if let Some(r) = remainder {
        if items[1].is_empty() {
            items[1] = r;
        } else {
            drops.push(r);
        }
    }
}

/// vanilla `AbstractFurnaceBlockEntity.serverTick` over `items` = [ingredient, fuel, result].
/// `hint` is the last used recipe id (vanilla `quickCheck` cache).
#[allow(clippy::too_many_arguments)]
pub fn server_tick(
    ctx: &mut Ctx,
    pos: BlockPos,
    state: BlockState,
    kind: CookingKind,
    items: &mut [ItemStack; 3],
    st: &mut FurnaceState,
    max_stack: i32,
    hint: &mut Option<String>,
) -> TickResult {
    let mut out = TickResult::default();
    let was_lit;
    let mut is_lit;
    if st.lit_time_remaining > 0 {
        was_lit = true;
        st.lit_time_remaining -= 1;
        is_lit = st.lit_time_remaining > 0;
    } else {
        was_lit = false;
        is_lit = false;
    }
    let has_ingredient = !items[0].is_empty();
    let has_fuel = !items[1].is_empty();
    if is_lit || (has_fuel && has_ingredient) {
        if has_ingredient {
            let res = crate::item::resources::get();
            let recipe = res.recipes.cooking_recipe_for(kind, &items[0], hint.as_deref());
            if let Some(r) = recipe
                && let RecipeKind::Cooking { result, cooking_time, .. } = &r.kind
            {
                *hint = Some(r.id.clone());
                let burn_result = result.create();
                if !burn_result.is_empty() && can_burn(items, max_stack, &burn_result) {
                    if !is_lit {
                        let fuel = items[1].clone();
                        let lit_time = burn_duration(ctx, pos, state, &fuel);
                        let speed = speed_multiplier(ctx, pos, state, &fuel);
                        st.lit_time_remaining = lit_time;
                        st.lit_total_time = lit_time;
                        st.speed_multiplier = speed;
                        if st.cooking_total_time > 0 && st.cooking_timer < st.cooking_total_time {
                            // vanilla: `float completionRatio = cookingTimer / cookingTotalTime` is an
                            // integer division
                            let ratio = (st.cooking_timer / st.cooking_total_time) as f32;
                            st.cooking_total_time = total_cook_time(*cooking_time, st.speed_multiplier);
                            st.cooking_timer = (ratio * st.cooking_total_time as f32).ceil() as i32;
                        }
                        if lit_time > 0 {
                            consume_fuel(items, &mut out.drops);
                            is_lit = true;
                            out.changed = true;
                        }
                    }
                    if is_lit {
                        st.cooking_timer += 1;
                        if st.cooking_timer >= st.cooking_total_time {
                            st.cooking_timer = 0;
                            st.cooking_total_time = total_cook_time(*cooking_time, st.speed_multiplier);
                            burn(items, &burn_result);
                            out.recipe_used = Some(r.id.clone());
                            out.changed = true;
                        }
                    } else {
                        st.cooking_timer = 0;
                    }
                } else {
                    st.cooking_timer = 0;
                }
            }
        } else {
            st.cooking_timer = 0;
        }
    } else if st.cooking_timer > 0 {
        st.cooking_timer = (st.cooking_timer - 2).clamp(0, st.cooking_total_time);
    }
    if was_lit != is_lit {
        out.changed = true;
        out.lit = Some(is_lit);
    }
    out
}

/// vanilla `AbstractFurnaceBlockEntity.createExperience`: `floor(amount * xp)` plus a random
/// rounding of the fraction (`random.nextFloat() < fraction`).
pub fn experience(rng: &mut dyn mc_worldgen::random::Rng, amount: i32, xp_per_item: f32) -> i32 {
    let total = amount as f32 * xp_per_item;
    let mut whole = total.floor() as i32;
    let frac = total - whole as f32;
    if frac != 0.0 && rng.next_float() < frac {
        whole += 1;
    }
    whole
}

/// NBT of the timers (vanilla `saveAdditional` keys, ints)
pub fn save_state(st: &FurnaceState, out: &mut Compound) {
    out.insert("cooking_time_spent".into(), Tag::Int(st.cooking_timer));
    out.insert("cooking_total_time".into(), Tag::Int(st.cooking_total_time));
    out.insert("lit_time_remaining".into(), Tag::Int(st.lit_time_remaining));
    out.insert("lit_total_time".into(), Tag::Int(st.lit_total_time));
}

/// vanilla `loadAdditional` (missing keys → 0)
pub fn load_state(c: &Compound) -> FurnaceState {
    let s = |k: &str| c.get(k).and_then(|v| v.as_i32()).unwrap_or(0);
    FurnaceState {
        cooking_timer: s("cooking_time_spent"),
        cooking_total_time: s("cooking_total_time"),
        lit_time_remaining: s("lit_time_remaining"),
        lit_total_time: s("lit_total_time"),
        speed_multiplier: 1.0,
    }
}

// ---- block entity -------------------------------------------------------------------------------

/// vanilla `AbstractFurnaceBlockEntity` (`furnace`, `blast_furnace`, `smoker` types): the three
/// slots, the timers, `RecipesUsed`, ticking via [`server_tick`].
pub struct FurnaceBlockEntity {
    pub kind: CookingKind,
    pub items: Vec<ItemStack>,
    pub state: FurnaceState,
    /// vanilla `recipesUsed` (recipe id → count, insertion order)
    pub recipes_used: Vec<(String, i32)>,
    /// vanilla `quickCheck` last recipe
    pub hint: Option<String>,
}

impl FurnaceBlockEntity {
    pub fn new(kind: CookingKind) -> FurnaceBlockEntity {
        FurnaceBlockEntity { kind, items: vec![ItemStack::EMPTY; 3], state: FurnaceState::default(), recipes_used: Vec::new(), hint: None }
    }
    /// The block entity type name's cooking kind.
    pub fn kind_of(type_name: &str) -> Option<CookingKind> {
        Some(match type_name {
            "minecraft:furnace" => CookingKind::Smelting,
            "minecraft:blast_furnace" => CookingKind::Blasting,
            "minecraft:smoker" => CookingKind::Smoking,
            _ => return None,
        })
    }
    /// vanilla `ContainerData` of the menu (lit remaining, lit total, cooking timer, total)
    pub fn data(&self) -> [i32; 4] {
        [self.state.lit_time_remaining, self.state.lit_total_time, self.state.cooking_timer, self.state.cooking_total_time]
    }
    /// vanilla `setRecipeUsed`
    pub fn set_recipe_used(&mut self, id: &str) {
        match self.recipes_used.iter_mut().find(|(k, _)| k == id) {
            Some(e) => e.1 += 1,
            None => self.recipes_used.push((id.to_owned(), 1)),
        }
    }
}

impl crate::block_entity::BlockEntityLogic for FurnaceBlockEntity {
    fn load(&mut self, nbt: &Compound) {
        self.items = vec![ItemStack::EMPTY; 3];
        crate::block_entity::chest::load_items(nbt, &mut self.items);
        self.state = load_state(nbt);
        self.state.speed_multiplier = nbt.get("speed_multiplier").and_then(|v| v.as_f64()).map(|v| v as f32).unwrap_or(1.0);
        self.recipes_used.clear();
        if let Some(Tag::Compound(c)) = nbt.get("RecipesUsed") {
            for (k, v) in c {
                if let Some(n) = v.as_i32() {
                    self.recipes_used.push((mc_registry::qualified(k), n));
                }
            }
        }
    }
    fn save(&self, out: &mut Compound) {
        save_state(&self.state, out);
        out.insert("speed_multiplier".into(), Tag::Float(self.state.speed_multiplier));
        crate::block_entity::chest::save_items(&self.items, out);
        let mut used = Compound::new();
        for (k, v) in &self.recipes_used {
            used.insert(k.clone(), Tag::Int(*v));
        }
        out.insert("RecipesUsed".into(), Tag::Compound(used));
    }
    fn owned_keys(&self) -> &'static [&'static str] {
        &["Items", "cooking_time_spent", "cooking_total_time", "lit_time_remaining", "lit_total_time", "speed_multiplier", "RecipesUsed"]
    }
    fn ticks(&self, _state: BlockState) -> bool {
        true
    }
    /// vanilla `AbstractFurnaceBlockEntity.serverTick`
    fn tick(&mut self, ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
        let mut items: [ItemStack; 3] = [self.items[0].clone(), self.items[1].clone(), self.items[2].clone()];
        let r = server_tick(ctx, pos, state, self.kind, &mut items, &mut self.state, 99, &mut self.hint);
        self.items = items.to_vec();
        if let Some(id) = &r.recipe_used {
            self.set_recipe_used(id);
        }
        for d in r.drops {
            crate::block_entity::drop_item_stack(ctx, pos, d);
        }
        if let Some(lit) = r.lit {
            let s = state.with("lit", if lit { "true" } else { "false" }).unwrap_or(state);
            ctx.set_block(pos, s, 3);
        }
        if r.changed {
            // vanilla setChanged(level, pos, state): chunk dirty + comparator update
            ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
            ctx.update_neighbour_for_output_signal(pos, state.block());
        }
    }
    fn container(&mut self) -> Option<&mut Vec<ItemStack>> {
        Some(&mut self.items)
    }
    fn container_ref(&self) -> Option<&Vec<ItemStack>> {
        Some(&self.items)
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// vanilla `AbstractFurnaceBlockEntity.setItem`: a new ingredient (not the same item and
/// components) resets the cooking timer and recomputes the total time.
pub fn on_set_item(be: &mut FurnaceBlockEntity, slot: usize, old: &ItemStack, new: &ItemStack) {
    let same = !new.is_empty() && crate::item::same_item_same_components(old, new);
    if slot != 0 || same {
        return;
    }
    be.state.cooking_total_time = total_cook_time_for(be.kind, new, &be.state);
    be.state.cooking_timer = 0;
}

/// vanilla `getRecipesToAwardAndPopExperience` (orbs at `at`); returns the recipe ids and
/// clears nothing (the caller clears `recipesUsed` when awarding to a player).
pub fn pop_experience(ctx: &mut Ctx, used: &[(String, i32)], at: Vec3) -> Vec<String> {
    let res = crate::item::resources::get();
    let mut ids = Vec::new();
    for (id, count) in used {
        let Some(r) = res.recipes.by_id(id) else { continue };
        ids.push(id.clone());
        let xp = match &r.kind {
            RecipeKind::Cooking { experience: x, .. } => *x,
            _ => 0.0,
        };
        // vanilla createExperience: floor + frac with the level random
        let total = *count as f32 * xp;
        let mut reward = crate::physics::floor(total as f64);
        let frac = total - total.floor();
        if frac != 0.0 && ctx.level.random.next_float() < frac {
            reward += 1;
        }
        crate::entity::types::experience_orb::award(ctx, at, reward);
    }
    ids
}
