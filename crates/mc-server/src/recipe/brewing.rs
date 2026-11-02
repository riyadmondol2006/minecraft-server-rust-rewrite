//! Brewing (vanilla 26.3 `BrewingStandBlockEntity`: data-driven `minecraft:brewing` recipes,
//! the `minecraft:brewing_fuel` component, `serverTick` / `isBrewable` / `doBrew`).
//!
//! OWNERSHIP: agent C.

use std::sync::Arc;

use mc_data::BlockState;
use mc_nbt::{Compound, Tag};
use mc_protocol::types::BlockPos;

use super::RecipeKind;
use super::furnace::{params, with_context};
use crate::game::ctx::Ctx;
use crate::item::ItemStack;
use crate::loot::number::{FloatProvider, IntProvider};

/// vanilla `BrewingStandBlockEntity` (5 slots: 3 bottles, ingredient, fuel)
pub struct BrewingStandBlockEntity {
    pub items: Vec<ItemStack>,
    pub brew_time: i32,
    pub total_brew_time: i32,
    /// vanilla `lastPotionCount` (None until the first tick)
    pub last_potion_count: Option<[bool; 3]>,
    /// vanilla `ingredient` (item id remembered while brewing)
    pub ingredient: i32,
    pub fuel: i32,
    pub total_fuel: i32,
    pub speed_multiplier: f32,
}

impl Default for BrewingStandBlockEntity {
    fn default() -> Self {
        BrewingStandBlockEntity {
            items: vec![ItemStack::EMPTY; 5],
            brew_time: 0,
            total_brew_time: 400,
            last_potion_count: None,
            ingredient: 0,
            fuel: 0,
            total_fuel: 20,
            speed_multiplier: 1.0,
        }
    }
}

impl BrewingStandBlockEntity {
    /// vanilla `dataAccess` (brew time, fuel, total brew time, total fuel)
    pub fn data(&self) -> [i32; 4] {
        [self.brew_time, self.fuel, self.total_brew_time, self.total_fuel]
    }
}

/// (uses, speed multiplier) holders of a `minecraft:brewing_fuel` component
type FuelProviders = (Option<crate::loot::Holder<IntProvider>>, Option<crate::loot::Holder<FloatProvider>>);

fn brewing_fuel(fuel: &ItemStack) -> Option<FuelProviders> {
    let tag = fuel.component("minecraft:brewing_fuel")?;
    let json = crate::item::json_nbt::nbt_to_json(&tag);
    let res = crate::item::resources::get();
    let tags = crate::predicate::Tags::from_resources(&res);
    let uses = json.get("uses").and_then(|v| IntProvider::parse_holder(v, &tags).ok());
    let speed = json.get("speed_multiplier").and_then(|v| FloatProvider::parse_holder(v, &tags).ok());
    Some((uses, speed))
}

/// vanilla `isBrewable`
fn is_brewable(items: &[ItemStack]) -> bool {
    let ingredient = &items[3];
    if ingredient.is_empty() {
        return false;
    }
    let res = crate::item::resources::get();
    if !res.recipes.property_set_contains("minecraft:brewing_reagent", ingredient) {
        return false;
    }
    items[..3].iter().any(|s| !s.is_empty() && res.recipes.brewing_recipe_for(s, ingredient).is_some())
}

/// vanilla `doBrew`
fn do_brew(ctx: &mut Ctx, pos: BlockPos, items: &mut [ItemStack]) {
    let res = crate::item::resources::get();
    let ingredient = items[3].clone();
    for dest in items.iter_mut().take(3) {
        if let Some(r) = res.recipes.brewing_recipe_for(dest, &ingredient)
            && let RecipeKind::Brewing { output, .. } = &r.kind
        {
            *dest = output.create();
        }
    }
    let remainder = super::crafting_remainder(ingredient.item_name()).and_then(|n| ItemStack::of(n, 1));
    let mut ing = ingredient;
    ing.shrink(1);
    if let Some(rem) = remainder {
        if ing.is_empty() {
            ing = rem;
        } else {
            crate::block_entity::drop_item_stack(ctx, pos, rem);
        }
    }
    items[3] = ing.normalized();
    ctx.level_event(None, 1035, pos, 0);
}

impl crate::block_entity::BlockEntityLogic for BrewingStandBlockEntity {
    fn load(&mut self, nbt: &Compound) {
        self.items = vec![ItemStack::EMPTY; 5];
        crate::block_entity::chest::load_items(nbt, &mut self.items);
        let i = |k: &str, d: i32| nbt.get(k).and_then(|v| v.as_i32()).unwrap_or(d);
        self.brew_time = i("BrewTime", 0);
        self.total_brew_time = i("total_brew_time", 400);
        if self.brew_time > 0 {
            self.ingredient = self.items[3].item;
        }
        self.fuel = i("Fuel", 0);
        self.total_fuel = i("total_fuel", 20);
        self.speed_multiplier = nbt.get("speed_multiplier").and_then(|v| v.as_f64()).map(|v| v as f32).unwrap_or(1.0);
    }
    fn save(&self, out: &mut Compound) {
        out.insert("BrewTime".into(), Tag::Int(self.brew_time));
        out.insert("total_brew_time".into(), Tag::Int(self.total_brew_time));
        crate::block_entity::chest::save_items(&self.items, out);
        out.insert("Fuel".into(), Tag::Int(self.fuel));
        out.insert("total_fuel".into(), Tag::Int(self.total_fuel));
        out.insert("speed_multiplier".into(), Tag::Float(self.speed_multiplier));
    }
    fn owned_keys(&self) -> &'static [&'static str] {
        &["Items", "BrewTime", "total_brew_time", "Fuel", "total_fuel", "speed_multiplier"]
    }
    fn ticks(&self, _state: BlockState) -> bool {
        true
    }
    /// vanilla `BrewingStandBlockEntity.serverTick`
    fn tick(&mut self, ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
        let mut changed = false;
        let fuel = self.items[4].clone();
        if self.fuel <= 0
            && let Some((uses, speed)) = brewing_fuel(&fuel)
        {
            let p = params(pos, state, None);
            self.fuel = match uses {
                Some(h) => with_context(ctx, &p, |lc| lc.int_provider(&h).map(|ip: Arc<IntProvider>| ip.get_int(lc)).unwrap_or(0)),
                None => 0,
            };
            self.total_fuel = self.fuel;
            self.speed_multiplier = match speed {
                Some(h) => with_context(ctx, &p, |lc| lc.float_provider(&h).map(|fp: Arc<FloatProvider>| fp.get_float(lc)).unwrap_or(1.0)),
                None => 1.0,
            };
            let remainder = super::crafting_remainder(fuel.item_name()).and_then(|n| ItemStack::of(n, 1));
            let mut f = fuel;
            f.shrink(1);
            if let Some(rem) = remainder {
                if f.is_empty() {
                    f = rem;
                } else {
                    crate::block_entity::drop_item_stack(ctx, pos, rem);
                }
            }
            self.items[4] = f.normalized();
            changed = true;
        }
        let brewable = is_brewable(&self.items);
        let ingredient = self.items[3].clone();
        if self.brew_time > 0 {
            self.brew_time -= 1;
            if self.brew_time == 0 && brewable {
                do_brew(ctx, pos, &mut self.items);
            } else if !brewable || ingredient.is_empty() || ingredient.item != self.ingredient {
                self.brew_time = 0;
            }
            changed = true;
        } else if brewable && self.fuel > 0 {
            let speed = if self.speed_multiplier > 0.0 { self.speed_multiplier } else { 1.0 };
            self.fuel -= 1;
            self.brew_time = (400.0f32 / speed).ceil() as i32;
            self.total_brew_time = self.brew_time;
            self.ingredient = ingredient.item;
            changed = true;
        }
        if changed {
            ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
            ctx.update_neighbour_for_output_signal(pos, state.block());
        }
        let bits = [!self.items[0].is_empty(), !self.items[1].is_empty(), !self.items[2].is_empty()];
        if self.last_potion_count != Some(bits) {
            self.last_potion_count = Some(bits);
            if state.block().name() != "minecraft:brewing_stand" {
                return;
            }
            let mut s = state;
            for (i, b) in bits.iter().enumerate() {
                s = s.with(&format!("has_bottle_{i}"), if *b { "true" } else { "false" }).unwrap_or(s);
            }
            ctx.set_block(pos, s, 2);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brewing_recipes_resolve() {
        let Some(res) = crate::item::resources::install_vanilla_for_tests() else { return };
        let mut water = ItemStack::of("minecraft:potion", 1).unwrap();
        water.set_component(
            "minecraft:potion_contents",
            Tag::Compound({
                let mut c = Compound::new();
                c.insert("potion".into(), Tag::String("minecraft:water".into()));
                c
            }),
        );
        let wart = ItemStack::of("minecraft:nether_wart", 1).unwrap();
        let r = res.recipes.brewing_recipe_for(&water, &wart).expect("water + nether wart");
        let RecipeKind::Brewing { output, .. } = &r.kind else { panic!() };
        let out = output.create();
        let pc = out.component("minecraft:potion_contents").unwrap();
        let p = match &*pc {
            Tag::Compound(c) => c.get("potion").and_then(|p| p.as_str()).unwrap().to_owned(),
            Tag::String(s) => s.clone(),
            _ => panic!(),
        };
        assert_eq!(p, "minecraft:awkward");
        assert!(res.recipes.property_set_contains("minecraft:brewing_reagent", &wart));
        assert!(res.recipes.property_set_contains("minecraft:brewing_input", &water));
    }
}
