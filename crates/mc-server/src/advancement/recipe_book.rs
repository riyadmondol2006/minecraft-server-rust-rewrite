//! The server recipe book (vanilla `ServerRecipeBook` / `RecipeBook`): known and highlighted
//! recipes per player, saved in the player NBT as `recipeBook`.
//!
//! OWNERSHIP: agent C.

use std::collections::{BTreeSet, HashMap};

use mc_nbt::{Compound, List, Tag};
use parking_lot::Mutex;
use uuid::Uuid;

use crate::game::ctx::Ctx;
use crate::item::ItemStack;

#[derive(Debug, Default, Clone)]
pub struct RecipeBook {
    pub known: BTreeSet<String>,
    pub highlight: BTreeSet<String>,
    /// vanilla `RecipeBookSettings` (raw keys kept)
    pub settings: Compound,
}

static STORE: Mutex<Option<HashMap<Uuid, RecipeBook>>> = Mutex::new(None);

pub fn with<R>(id: &Uuid, f: impl FnOnce(&mut RecipeBook) -> R) -> R {
    let mut g = STORE.lock();
    f(g.get_or_insert_with(HashMap::new).entry(*id).or_default())
}

pub fn knows(id: &Uuid, recipe: &str) -> bool {
    with(id, |b| b.known.contains(recipe))
}

/// vanilla `ServerRecipeBook.fromNbt` (player `recipeBook` compound)
pub fn load(id: &Uuid, c: Option<&Compound>) {
    let mut b = RecipeBook::default();
    if let Some(c) = c {
        let res = crate::item::resources::get();
        let ids = |k: &str| -> Vec<String> {
            c.get(k)
                .and_then(|t| t.as_list())
                .map(|l| l.iter().filter_map(|t| t.as_str().map(mc_registry::qualified)).collect())
                .unwrap_or_default()
        };
        // vanilla: unknown recipes are logged and skipped
        for r in ids("recipes") {
            if res.recipes.is_empty() || res.recipes.by_id(&r).is_some() {
                b.known.insert(r);
            }
        }
        for r in ids("toBeDisplayed") {
            if res.recipes.is_empty() || res.recipes.by_id(&r).is_some() {
                b.highlight.insert(r);
            }
        }
        for (k, v) in c {
            if k != "recipes" && k != "toBeDisplayed" {
                b.settings.insert(k.clone(), v.clone());
            }
        }
    }
    with(id, |x| *x = b);
}

/// vanilla `ServerRecipeBook.toNbt`
pub fn to_nbt(id: &Uuid) -> Compound {
    with(id, |b| {
        let mut c = b.settings.clone();
        c.insert("recipes".into(), Tag::List(List::String(b.known.iter().cloned().collect())));
        c.insert("toBeDisplayed".into(), Tag::List(List::String(b.highlight.iter().cloned().collect())));
        c
    })
}

pub fn unload(id: &Uuid) {
    if let Some(m) = STORE.lock().as_mut() {
        m.remove(id);
    }
}

/// vanilla `ServerPlayer.awardRecipes` → `ServerRecipeBook.addRecipes`: returns the newly
/// added (non-special) recipes. Packets (`RecipeBookAdd`) and the `recipe_unlocked` trigger are
/// sent by the caller's sync step.
pub fn add_recipes(id: &Uuid, recipes: &[String]) -> Vec<String> {
    let res = crate::item::resources::get();
    with(id, |b| {
        let mut added = Vec::new();
        for r in recipes {
            let Some(rec) = res.recipes.by_id(r) else { continue };
            if rec.is_special() || b.known.contains(r) {
                continue;
            }
            b.known.insert(r.clone());
            b.highlight.insert(r.clone());
            added.push(r.clone());
        }
        added
    })
}

/// vanilla `ServerRecipeBook.removeRecipes`: the known ones among `recipes` are forgotten.
pub fn remove_recipes(id: &Uuid, recipes: &[String]) -> Vec<String> {
    with(id, |b| {
        let mut removed = Vec::new();
        for r in recipes {
            if b.known.remove(r) {
                b.highlight.remove(r);
                removed.push(r.clone());
            }
        }
        removed
    })
}

/// vanilla `RecipeCraftingHolder.awardUsedRecipes(player, items)`: recipe_crafted trigger and
/// recipe unlock for non-special recipes.
pub fn award_used_recipe(ctx: &mut Ctx, player: usize, recipe: &str, _ingredients: &[ItemStack]) {
    let uuid = ctx.players[player].profile.id;
    let res = crate::item::resources::get();
    let Some(r) = res.recipes.by_id(recipe) else { return };
    let _ = uuid;
    super::triggers::recipe_crafted(ctx, player, recipe, _ingredients);
    if !r.is_special() {
        award_recipes(ctx, player, &[recipe.to_owned()]);
    }
}

/// vanilla `ServerPlayer.awardRecipes(recipes)` → `ServerRecipeBook.addRecipes`: unknown,
/// non-special recipes are added and highlighted, `recipe_unlocked` fires for each, and one
/// `RecipeBookAdd` (notification flag = the recipe's `show_notification`, so the client shows its
/// "New Recipe(s) Unlocked" toast) carries their displays. Returns the number of displays sent.
pub fn award_recipes(ctx: &mut Ctx, player: usize, recipes: &[String]) -> usize {
    let uuid = ctx.players[player].profile.id;
    let res = crate::item::resources::get();
    let d = super::recipe_display::displays();
    let mut entries: Vec<(usize, bool, bool)> = Vec::new();
    for r in recipes {
        let Some(rec) = res.recipes.by_id(r) else { continue };
        if rec.is_special() || knows(&uuid, r) {
            continue;
        }
        with(&uuid, |b| {
            b.known.insert(r.clone());
            b.highlight.insert(r.clone());
        });
        for &i in d.by_recipe.get(r).map(|v| v.as_slice()).unwrap_or(&[]) {
            entries.push((i, rec.show_notification, true));
        }
        super::triggers::recipe_unlocked(ctx, player, r);
    }
    if !entries.is_empty() {
        ctx.players[player].out.send_payload(super::recipe_display::add_packet(&entries, false));
    }
    entries.len()
}

/// vanilla `ServerPlayer.resetRecipes` → `ServerRecipeBook.removeRecipes` (+ `RecipeBookRemove`
/// with the display ids). Returns the number of displays removed.
pub fn take_recipes(p: &crate::game::player::Player, recipes: &[String]) -> usize {
    let d = super::recipe_display::displays();
    let removed = remove_recipes(&p.profile.id, recipes);
    let ids: Vec<i32> = removed.iter().flat_map(|r| d.by_recipe.get(r).cloned().unwrap_or_default()).map(|i| d.entries[i].id).collect();
    if !ids.is_empty() {
        p.out.send_payload(super::recipe_display::remove_packet(&ids));
    }
    ids.len()
}

// ---- packets -------------------------------------------------------------------------------------

/// vanilla `ClientboundUpdateRecipesPacket` payload: the recipe property sets and the stonecutter
/// recipe list (ingredients sent as direct item lists; vanilla sends tag-based ingredients as
/// tag references, which the client resolves to the same items).
pub fn update_recipes_payload() -> Vec<u8> {
    use mc_protocol::WriteExt;
    let res = crate::item::resources::get();
    let reg = crate::data::installed();
    let mut w = Vec::new();
    w.put_varint(mc_data::packets::play::clientbound::UPDATE_RECIPES);
    let sets = &res.recipes.property_sets;
    w.put_varint(sets.len() as i32);
    for (k, items) in sets {
        w.put_str(k);
        w.put_varint(items.len() as i32);
        for it in items {
            w.put_varint(*it as i32);
        }
    }
    let stonecutting: Vec<&crate::recipe::Recipe> = res.recipes.of_type(crate::recipe::RecipeType::Stonecutting).collect();
    let item_stack = mc_data::registries::SLOT_DISPLAY.id_of("minecraft:item_stack").unwrap_or(0) as i32;
    w.put_varint(stonecutting.len() as i32);
    for r in stonecutting {
        let crate::recipe::RecipeKind::Stonecutting { ingredient, result } = &r.kind else { continue };
        // HolderSet<Item>: count + 1, then direct ids
        w.put_varint(ingredient.0.len() as i32 + 1);
        for id in ingredient.iter() {
            w.put_varint(id as i32);
        }
        // SlotDisplay.ItemStackSlotDisplay(ItemStackTemplate): item, count, component patch
        w.put_varint(item_stack);
        let stack = result.create();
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
    w
}

/// vanilla `RecipeBookSettings` network form (crafting, furnace, blast furnace, smoker: open,
/// filtering) from the player's `recipeBook` NBT keys.
pub fn settings_payload(id: &Uuid) -> Vec<u8> {
    use mc_protocol::WriteExt;
    let keys = [
        ("isGuiOpen", "isFilteringCraftable"),
        ("isFurnaceGuiOpen", "isFurnaceFilteringCraftable"),
        ("isBlastingFurnaceGuiOpen", "isBlastingFurnaceFilteringCraftable"),
        ("isSmokerGuiOpen", "isSmokerFilteringCraftable"),
    ];
    let mut w = Vec::new();
    w.put_varint(mc_data::packets::play::clientbound::RECIPE_BOOK_SETTINGS);
    with(id, |b| {
        for (o, f) in keys {
            let flag = |k: &str| b.settings.get(k).and_then(|t| t.as_i32()).unwrap_or(0) != 0;
            w.put_bool(flag(o));
            w.put_bool(flag(f));
        }
    });
    w
}

/// vanilla `PlayerList.placeNewPlayer` recipe part: `ClientboundUpdateRecipesPacket` and
/// `ServerRecipeBook.sendInitialRecipeBook` (settings, then every known recipe's displays,
/// highlighted when not yet seen, replacing the client's book).
pub fn send_on_join(p: &crate::game::player::Player) {
    p.out.send_payload(update_recipes_payload());
    p.out.send_payload(settings_payload(&p.profile.id));
    let d = super::recipe_display::displays();
    let entries: Vec<(usize, bool, bool)> = with(&p.profile.id, |b| {
        b.known
            .iter()
            .flat_map(|r| d.by_recipe.get(r).cloned().unwrap_or_default().into_iter().map(|i| (i, false, b.highlight.contains(r))))
            .collect()
    });
    p.out.send_payload(super::recipe_display::add_packet(&entries, true));
}

/// vanilla `ServerRecipeBook.removeHighlight` (`RecipeBookSeenRecipe` with a display id)
pub fn seen_display(id: &Uuid, display: i32) {
    if let Some(r) = super::recipe_display::recipe_of_display(display) {
        with(id, |b| {
            b.highlight.remove(&r);
        });
    }
}

#[cfg(test)]
mod tests {
    /// Writes the UpdateRecipes body for `tools/oracle-c/run.sh decode-recipes
    /// run/gameplay-c/update_recipes.bin run/gameplay-c/update_recipes_check.json`.
    #[test]
    #[ignore]
    fn update_recipes_write_payload() {
        crate::item::resources::install_vanilla_for_tests().expect("vanilla data");
        let p = super::update_recipes_payload();
        let (_, body) = mc_protocol::packets::split_id(&p).unwrap();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/gameplay-c");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("update_recipes.bin"), body).unwrap();
    }
}
