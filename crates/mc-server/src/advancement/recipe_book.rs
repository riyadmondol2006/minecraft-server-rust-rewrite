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
    if !r.is_special() {
        add_recipes(&uuid, &[recipe.to_owned()]);
    }
}

/// vanilla `ServerPlayer.awardRecipes(recipes)` (recipe book add; the `RecipeBookAdd` packet and
/// `recipe_unlocked` trigger are sent by the recipe book sync)
pub fn award_recipes(ctx: &mut Ctx, player: usize, recipes: &[String]) -> Vec<String> {
    let uuid = ctx.players[player].profile.id;
    add_recipes(&uuid, recipes)
}
