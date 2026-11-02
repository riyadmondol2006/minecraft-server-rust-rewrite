//! vanilla recipe displays for the recipe book: `Recipe.display()` of every recipe class,
//! `SlotDisplay` / `RecipeDisplay` stream codecs, `RecipeDisplayEntry` and
//! `RecipeManager.unpackRecipeInfo` (display ids in recipe order, group ids, recipe book
//! categories, `placementInfo().ingredients()` as crafting requirements).
//!
//! Ingredients are sent as direct item lists (`HolderSet` with ids, sorted by item id) where
//! vanilla sends tag references for tag ingredients; the client resolves both to the same items
//! (only the cycling order of a slot's items can differ).
//!
//! OWNERSHIP: gameplay (recipe book).

use std::collections::HashMap;
use std::sync::Arc;

use mc_protocol::WriteExt;
use parking_lot::Mutex;

use crate::predicate::IdSet;
use crate::recipe::{CookingKind, Recipe, RecipeKind, Template};

/// One `RecipeDisplayEntry` (encoded) and the recipe it belongs to.
pub struct DisplayEntry {
    pub id: i32,
    pub recipe: String,
    /// `RecipeDisplayEntry.STREAM_CODEC` bytes
    pub bytes: Vec<u8>,
}

/// vanilla `RecipeManager.allDisplays` + `recipeToDisplay`
pub struct Displays {
    pub entries: Vec<DisplayEntry>,
    pub by_recipe: HashMap<String, Vec<usize>>,
}

fn slot_id(name: &str) -> i32 {
    mc_data::registries::SLOT_DISPLAY.id_of(name).map(|i| i as i32).unwrap_or(0)
}
fn display_id(name: &str) -> i32 {
    mc_data::registries::RECIPE_DISPLAY.id_of(name).map(|i| i as i32).unwrap_or(0)
}
fn category_id(name: &str) -> i32 {
    mc_data::registries::RECIPE_BOOK_CATEGORY.id_of(name).map(|i| i as i32).unwrap_or(0)
}
fn item_id(name: &str) -> i32 {
    mc_data::registries::ITEM.id_of(name).map(|i| i as i32).unwrap_or(0)
}

/// `ByteBufCodecs.holderSet(ITEM)` for a direct list (count + 1, then ids)
fn holder_set(w: &mut Vec<u8>, set: &IdSet) {
    w.put_varint(set.0.len() as i32 + 1);
    for id in set.iter() {
        w.put_varint(id as i32);
    }
}

/// `SlotDisplay` values (vanilla `SlotDisplays` types)
enum Slot {
    Empty,
    AnyFuel,
    WithAnyPotion(Box<Slot>),
    OnlyWithComponent(Box<Slot>, i32),
    Item(i32),
    Stack(crate::item::ItemStack),
    Tag(IdSet),
    Dyed(Box<Slot>, Box<Slot>),
    SmithingTrim(Box<Slot>, Box<Slot>, i32),
    Composite(Vec<Slot>),
}

impl Slot {
    fn encode(&self, w: &mut Vec<u8>, reg: Option<&crate::data::GameData>) {
        match self {
            Slot::Empty => w.put_varint(slot_id("minecraft:empty")),
            Slot::AnyFuel => w.put_varint(slot_id("minecraft:any_fuel")),
            Slot::WithAnyPotion(s) => {
                w.put_varint(slot_id("minecraft:with_any_potion"));
                s.encode(w, reg);
            }
            Slot::OnlyWithComponent(s, comp) => {
                w.put_varint(slot_id("minecraft:only_with_component"));
                s.encode(w, reg);
                w.put_varint(*comp);
            }
            Slot::Item(i) => {
                w.put_varint(slot_id("minecraft:item"));
                w.put_varint(*i);
            }
            Slot::Stack(stack) => {
                // ItemStackSlotDisplay(ItemStackTemplate): item, count, component patch
                w.put_varint(slot_id("minecraft:item_stack"));
                let net = match reg {
                    Some(r) => stack.to_network(r),
                    None => mc_protocol::types::ItemStack::new(stack.item, stack.count),
                };
                w.put_varint(net.item);
                w.put_varint(net.count);
                w.put_varint(net.added.len() as i32);
                w.put_varint(net.removed.len() as i32);
                for c in &net.added {
                    w.put_varint(c.type_id);
                    w.extend_from_slice(&c.data);
                }
                for c in &net.removed {
                    w.put_varint(*c);
                }
            }
            Slot::Tag(set) => {
                w.put_varint(slot_id("minecraft:tag"));
                holder_set(w, set);
            }
            Slot::Dyed(dye, target) => {
                w.put_varint(slot_id("minecraft:dyed"));
                dye.encode(w, reg);
                target.encode(w, reg);
            }
            Slot::SmithingTrim(base, material, pattern) => {
                w.put_varint(slot_id("minecraft:smithing_trim"));
                base.encode(w, reg);
                material.encode(w, reg);
                // Holder<TrimPattern>: registry reference = id + 1
                w.put_varint(pattern + 1);
            }
            Slot::Composite(list) => {
                w.put_varint(slot_id("minecraft:composite"));
                w.put_varint(list.len() as i32);
                for s in list {
                    s.encode(w, reg);
                }
            }
        }
    }
}

fn stack(t: &Template) -> Slot {
    Slot::Stack(t.create())
}

/// `Ingredient.display()`
fn ing(i: &IdSet) -> Slot {
    Slot::Tag(i.clone())
}

/// vanilla `RecipeDisplay` values
enum Display {
    Shapeless { ingredients: Vec<Slot>, result: Slot, station: Slot },
    Shaped { width: i32, height: i32, ingredients: Vec<Slot>, result: Slot, station: Slot },
    Furnace { ingredient: Slot, fuel: Slot, result: Slot, station: Slot, duration: i32, experience: f32 },
    Stonecutter { input: Slot, result: Slot, station: Slot },
    Smithing { template: Slot, base: Slot, addition: Slot, result: Slot, station: Slot },
}

impl Display {
    fn encode(&self, w: &mut Vec<u8>, reg: Option<&crate::data::GameData>) {
        match self {
            Display::Shapeless { ingredients, result, station } => {
                w.put_varint(display_id("minecraft:crafting_shapeless"));
                w.put_varint(ingredients.len() as i32);
                for s in ingredients {
                    s.encode(w, reg);
                }
                result.encode(w, reg);
                station.encode(w, reg);
            }
            Display::Shaped { width, height, ingredients, result, station } => {
                w.put_varint(display_id("minecraft:crafting_shaped"));
                w.put_varint(*width);
                w.put_varint(*height);
                w.put_varint(ingredients.len() as i32);
                for s in ingredients {
                    s.encode(w, reg);
                }
                result.encode(w, reg);
                station.encode(w, reg);
            }
            Display::Furnace { ingredient, fuel, result, station, duration, experience } => {
                w.put_varint(display_id("minecraft:furnace"));
                ingredient.encode(w, reg);
                fuel.encode(w, reg);
                result.encode(w, reg);
                station.encode(w, reg);
                w.put_varint(*duration);
                w.put_f32(*experience);
            }
            Display::Stonecutter { input, result, station } => {
                w.put_varint(display_id("minecraft:stonecutter"));
                input.encode(w, reg);
                result.encode(w, reg);
                station.encode(w, reg);
            }
            Display::Smithing { template, base, addition, result, station } => {
                w.put_varint(display_id("minecraft:smithing"));
                template.encode(w, reg);
                base.encode(w, reg);
                addition.encode(w, reg);
                result.encode(w, reg);
                station.encode(w, reg);
            }
        }
    }
}

fn crafting_table() -> Slot {
    Slot::Item(item_id("minecraft:crafting_table"))
}

/// vanilla `Recipe.display()` of the recipe classes (special recipes have none)
fn displays_of(r: &Recipe) -> Vec<Display> {
    match &r.kind {
        RecipeKind::Shaped(s) => vec![Display::Shaped {
            width: s.width as i32,
            height: s.height as i32,
            ingredients: s.ingredients.iter().map(|i| i.as_ref().map(ing).unwrap_or(Slot::Empty)).collect(),
            result: stack(&s.result),
            station: crafting_table(),
        }],
        RecipeKind::Shapeless { ingredients, result } => vec![Display::Shapeless {
            ingredients: ingredients.iter().map(ing).collect(),
            result: stack(result),
            station: crafting_table(),
        }],
        RecipeKind::Transmute { input, material, material_count, result_item, result, add_material_count } => {
            // TransmuteRecipe.display: one shapeless display per material count
            let min = material_count.min.unwrap_or(1);
            let max = material_count.max.unwrap_or(8);
            let mut out = Vec::new();
            let mut slots = vec![ing(input)];
            for n in min..=max.min(min + 64) {
                slots.push(ing(material));
                let count = if *add_material_count { n + result.count } else { result.count };
                let res = match result_item {
                    Some(item) => Slot::Stack(resolve(result, *item, count)),
                    None => Slot::Composite(input.iter().map(|i| Slot::Stack(resolve(result, i as i32, count))).collect()),
                };
                out.push(Display::Shapeless {
                    ingredients: slots.iter().map(clone_slot).collect(),
                    result: res,
                    station: crafting_table(),
                });
            }
            out
        }
        RecipeKind::Dye { target, dye, .. } => {
            let dye_comp = crate::item::component_type_id("minecraft:dye").unwrap_or(0);
            let dyes = || Slot::OnlyWithComponent(Box::new(ing(dye)), dye_comp);
            vec![Display::Shapeless {
                ingredients: vec![ing(target), dyes()],
                result: Slot::Dyed(Box::new(dyes()), Box::new(ing(target))),
                station: crafting_table(),
            }]
        }
        RecipeKind::Imbue { source, material, result } => {
            let m = || ing(material);
            let src = Slot::WithAnyPotion(Box::new(ing(source)));
            vec![Display::Shaped {
                width: 3,
                height: 3,
                ingredients: vec![m(), m(), m(), m(), src, m(), m(), m(), m()],
                result: Slot::WithAnyPotion(Box::new(stack(result))),
                station: crafting_table(),
            }]
        }
        RecipeKind::Cooking { kind, ingredient, result, experience, cooking_time } => {
            let icon = match kind {
                CookingKind::Smelting => "minecraft:furnace",
                CookingKind::Blasting => "minecraft:blast_furnace",
                CookingKind::Smoking => "minecraft:smoker",
                CookingKind::Campfire => "minecraft:campfire",
            };
            vec![Display::Furnace {
                ingredient: ing(ingredient),
                fuel: Slot::AnyFuel,
                result: stack(result),
                station: Slot::Item(item_id(icon)),
                duration: *cooking_time,
                experience: *experience,
            }]
        }
        RecipeKind::Stonecutting { ingredient, result } => vec![Display::Stonecutter {
            input: ing(ingredient),
            result: stack(result),
            station: Slot::Item(item_id("minecraft:stonecutter")),
        }],
        RecipeKind::SmithingTransform { template, base, addition, result } => vec![Display::Smithing {
            template: template.as_ref().map(ing).unwrap_or(Slot::Empty),
            base: ing(base),
            addition: addition.as_ref().map(ing).unwrap_or(Slot::Empty),
            result: stack(result),
            station: Slot::Item(item_id("minecraft:smithing_table")),
        }],
        RecipeKind::SmithingTrim { template, base, addition, pattern } => {
            let pid = crate::data::installed().and_then(|d| d.id("minecraft:trim_pattern", pattern)).unwrap_or(0);
            vec![Display::Smithing {
                template: ing(template),
                base: ing(base),
                addition: ing(addition),
                result: Slot::SmithingTrim(Box::new(ing(base)), Box::new(ing(addition)), pid),
                station: Slot::Item(item_id("minecraft:smithing_table")),
            }]
        }
        _ => Vec::new(),
    }
}

fn clone_slot(s: &Slot) -> Slot {
    match s {
        Slot::Tag(t) => Slot::Tag(t.clone()),
        Slot::Item(i) => Slot::Item(*i),
        Slot::Empty => Slot::Empty,
        Slot::AnyFuel => Slot::AnyFuel,
        Slot::Stack(st) => Slot::Stack(st.clone()),
        Slot::WithAnyPotion(b) => Slot::WithAnyPotion(Box::new(clone_slot(b))),
        Slot::OnlyWithComponent(b, c) => Slot::OnlyWithComponent(Box::new(clone_slot(b)), *c),
        Slot::Dyed(a, b) => Slot::Dyed(Box::new(clone_slot(a)), Box::new(clone_slot(b))),
        Slot::SmithingTrim(a, b, p) => Slot::SmithingTrim(Box::new(clone_slot(a)), Box::new(clone_slot(b)), *p),
        Slot::Composite(l) => Slot::Composite(l.iter().map(clone_slot).collect()),
    }
}

/// vanilla `ItemStackTemplate.resolve(item, count)` (the template's components on `item`)
fn resolve(t: &Template, item: i32, count: i32) -> crate::item::ItemStack {
    let mut s = t.create();
    s.item = item;
    s.count = count;
    s
}

/// vanilla `Recipe.recipeBookCategory()`
fn category(r: &Recipe) -> &'static str {
    let c = r.category.as_deref().unwrap_or("misc");
    match &r.kind {
        RecipeKind::Cooking { kind, .. } => match kind {
            CookingKind::Smelting => match c {
                "blocks" => "minecraft:furnace_blocks",
                "food" => "minecraft:furnace_food",
                _ => "minecraft:furnace_misc",
            },
            CookingKind::Blasting => match c {
                "blocks" => "minecraft:blast_furnace_blocks",
                _ => "minecraft:blast_furnace_misc",
            },
            CookingKind::Smoking => "minecraft:smoker_food",
            CookingKind::Campfire => "minecraft:campfire",
        },
        RecipeKind::Stonecutting { .. } => "minecraft:stonecutter",
        RecipeKind::SmithingTransform { .. } | RecipeKind::SmithingTrim { .. } => "minecraft:smithing",
        _ => match c {
            "building" => "minecraft:crafting_building_blocks",
            "equipment" => "minecraft:crafting_equipment",
            "redstone" => "minecraft:crafting_redstone",
            _ => "minecraft:crafting_misc",
        },
    }
}

/// vanilla `placementInfo().ingredients()` (present ingredients in slot order)
fn placement_ingredients(r: &Recipe) -> Vec<IdSet> {
    match &r.kind {
        RecipeKind::Shaped(s) => s.ingredients.iter().flatten().cloned().collect(),
        RecipeKind::Shapeless { ingredients, .. } => ingredients.clone(),
        RecipeKind::Transmute { input, material, material_count, .. } => {
            let max = material_count.max.unwrap_or(8).clamp(0, 64);
            let mut v = vec![input.clone()];
            v.extend(std::iter::repeat_n(material.clone(), max as usize));
            v
        }
        RecipeKind::Dye { target, dye, .. } => vec![target.clone(), dye.clone()],
        RecipeKind::Imbue { source, material, .. } => {
            let mut v = vec![material.clone(); 4];
            v.push(source.clone());
            v.extend(std::iter::repeat_n(material.clone(), 4));
            v
        }
        RecipeKind::Cooking { ingredient, .. } | RecipeKind::Stonecutting { ingredient, .. } => vec![ingredient.clone()],
        RecipeKind::SmithingTransform { template, base, addition, .. } => {
            template.iter().cloned().chain(std::iter::once(base.clone())).chain(addition.iter().cloned()).collect()
        }
        RecipeKind::SmithingTrim { template, base, addition, .. } => vec![template.clone(), base.clone(), addition.clone()],
        _ => Vec::new(),
    }
}

/// vanilla `RecipeManager.unpackRecipeInfo`
fn build(recipes: &crate::recipe::RecipeManager) -> Displays {
    let reg = crate::data::installed();
    let mut entries = Vec::new();
    let mut by_recipe: HashMap<String, Vec<usize>> = HashMap::new();
    let mut groups: HashMap<String, i32> = HashMap::new();
    for r in recipes.iter() {
        let group = if r.group.is_empty() {
            None
        } else {
            let n = groups.len() as i32;
            Some(*groups.entry(r.group.clone()).or_insert(n))
        };
        let requirements = if r.is_special() { None } else { Some(placement_ingredients(r)) };
        for d in displays_of(r) {
            let id = entries.len() as i32;
            let mut w = Vec::new();
            w.put_varint(id);
            d.encode(&mut w, reg);
            // ByteBufCodecs.OPTIONAL_VAR_INT: 0 = empty, else value + 1
            w.put_varint(group.map(|g| g + 1).unwrap_or(0));
            w.put_varint(category_id(category(r)));
            match &requirements {
                Some(list) => {
                    w.put_bool(true);
                    w.put_varint(list.len() as i32);
                    for i in list {
                        holder_set(&mut w, i);
                    }
                }
                None => w.put_bool(false),
            }
            by_recipe.entry(r.id.clone()).or_default().push(entries.len());
            entries.push(DisplayEntry { id, recipe: r.id.clone(), bytes: w });
        }
    }
    Displays { entries, by_recipe }
}

static CACHE: Mutex<Option<(usize, Arc<Displays>)>> = Mutex::new(None);

/// The displays of the installed resources (rebuilt after `/reload`).
pub fn displays() -> Arc<Displays> {
    let res = crate::item::resources::get();
    let key = Arc::as_ptr(&res) as usize;
    let mut g = CACHE.lock();
    if let Some((k, d)) = g.as_ref()
        && *k == key
    {
        return d.clone();
    }
    let d = Arc::new(build(&res.recipes));
    *g = Some((key, d.clone()));
    d
}

/// `ClientboundRecipeBookAddPacket(entries, replace)` payload; `entries` = (display index,
/// notification, highlight).
pub fn add_packet(entries: &[(usize, bool, bool)], replace: bool) -> Vec<u8> {
    let d = displays();
    let mut w = Vec::new();
    w.put_varint(mc_data::packets::play::clientbound::RECIPE_BOOK_ADD);
    w.put_varint(entries.len() as i32);
    for &(i, notification, highlight) in entries {
        w.extend_from_slice(&d.entries[i].bytes);
        // Entry flags: 1 = notification, 2 = highlight
        w.put_u8((notification as u8) | ((highlight as u8) << 1));
    }
    w.put_bool(replace);
    w
}

/// `ClientboundRecipeBookRemovePacket(ids)` payload
pub fn remove_packet(ids: &[i32]) -> Vec<u8> {
    let mut w = Vec::new();
    w.put_varint(mc_data::packets::play::clientbound::RECIPE_BOOK_REMOVE);
    w.put_varint(ids.len() as i32);
    for id in ids {
        w.put_varint(*id);
    }
    w
}

/// The recipe a display id belongs to (`PlaceRecipe` / `RecipeBookSeenRecipe`).
pub fn recipe_of_display(id: i32) -> Option<String> {
    let d = displays();
    usize::try_from(id).ok().and_then(|i| d.entries.get(i)).map(|e| e.recipe.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_non_special_recipe_has_a_display() {
        if crate::item::resources::install_vanilla_for_tests().is_none() {
            return;
        }
        let d = displays();
        let res = crate::item::resources::get();
        let mut missing = Vec::new();
        for r in res.recipes.iter() {
            if !r.is_special() && !d.by_recipe.contains_key(&r.id) {
                missing.push(r.id.clone());
            }
        }
        assert!(missing.is_empty(), "recipes without displays: {missing:?}");
        // ids are dense and in order
        for (i, e) in d.entries.iter().enumerate() {
            assert_eq!(e.id, i as i32);
        }
        assert!(d.entries.len() >= res.recipes.len() / 2);
    }

    /// Writes a RecipeBookAdd body with every display for `tools/oracle-c/run.sh
    /// decode-recipe-book run/gameplay-c/recipe_book_add.bin run/gameplay-c/recipe_book_check.json`.
    #[test]
    #[ignore]
    fn recipe_book_write_payload() {
        crate::item::resources::install_vanilla_for_tests().expect("vanilla data");
        if crate::data::installed().is_none() {
            // network forms of components and dynamic registry ids (trim patterns) need GameData
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reference/generated");
            let src = mc_registry::DirSource::new(root);
            crate::data::install(crate::data::GameData::from_source(&src, "test".into()).expect("game data"));
        }
        let d = displays();
        let all: Vec<(usize, bool, bool)> = (0..d.entries.len()).map(|i| (i, true, false)).collect();
        let p = add_packet(&all, true);
        let (_, body) = mc_protocol::packets::split_id(&p).unwrap();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/gameplay-c");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("recipe_book_add.bin"), body).unwrap();
        eprintln!("{} displays written", d.entries.len());
    }
}
