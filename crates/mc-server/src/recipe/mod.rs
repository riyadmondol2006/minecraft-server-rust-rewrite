//! Recipes (vanilla 26.3 `net.minecraft.world.item.crafting`): loading from data packs, the
//! `RecipeManager` lookups (`getRecipeFor` = first match in id order, optional hint first),
//! crafting (shaped, shapeless, transmute, dye, imbue, decorated pot, banner duplicate, book
//! cloning, repair, shield decoration, fireworks), cooking (smelting/blasting/smoking/campfire),
//! stonecutting and smithing (transform/trim).
//!
//! OWNERSHIP: agent C.

use mc_nbt::{Compound, List, Tag};
use serde_json::Value;

use crate::item::ItemStack;
use crate::predicate::{IdSet, Ints, PResult, Tags, obj, parse_id_set};

/// vanilla `Ingredient` (non-empty item holder set)
pub type Ingredient = IdSet;

fn ingredient(v: &Value, tags: &Tags) -> PResult<Ingredient> {
    let s = parse_id_set(v, "minecraft:item", tags)?;
    if s.0.is_empty() {
        return Err("Ingredients can't be empty".into());
    }
    if s.contains(0) {
        return Err("Ingredient can't contain air".into());
    }
    Ok(s)
}

fn test(i: &Ingredient, s: &ItemStack) -> bool {
    !s.is_empty() && i.contains(s.item as u32)
}

/// vanilla `Ingredient.testOptionalIngredient`
fn test_opt(i: &Option<Ingredient>, s: &ItemStack) -> bool {
    match i {
        Some(i) => test(i, s),
        None => s.is_empty(),
    }
}

/// vanilla `ItemStackTemplate` (`"id"` or `{id, count, components}`)
#[derive(Clone, Debug)]
pub struct Template {
    pub item: i32,
    pub count: i32,
    pub added: Vec<(String, Tag)>,
    pub removed: Vec<String>,
}

impl Template {
    pub fn parse(v: &Value) -> PResult<Template> {
        let (id, count, comps) = match v {
            Value::String(s) => (s.as_str(), 1, None),
            Value::Object(o) => (
                o.get("id").and_then(|i| i.as_str()).ok_or("result needs id")?,
                o.get("count").and_then(|c| c.as_i64()).unwrap_or(1),
                o.get("components"),
            ),
            _ => return Err("invalid item template".into()),
        };
        if !(1..=99).contains(&count) {
            return Err(format!("count {count} out of range"));
        }
        let item = mc_data::registries::ITEM.id_of(&mc_registry::qualified(id)).ok_or_else(|| format!("unknown item {id}"))? as i32;
        if item == 0 {
            return Err("template item can't be air".into());
        }
        let mut t = Template { item, count: count as i32, added: Vec::new(), removed: Vec::new() };
        if let Some(c) = comps {
            for (k, cv) in obj(c)? {
                if let Some(r) = k.strip_prefix('!') {
                    t.removed.push(mc_registry::qualified(r));
                } else {
                    let q = mc_registry::qualified(k);
                    crate::item::component_type_id(&q).ok_or_else(|| format!("unknown component {k}"))?;
                    t.added.push((q.clone(), crate::loot::function::component_value(&q, cv)));
                }
            }
        }
        Ok(t)
    }
    fn apply_patch(&self, s: &mut ItemStack) {
        for (k, v) in &self.added {
            s.set_component(k, v.clone());
        }
        for k in &self.removed {
            s.remove_component(k);
        }
    }
    /// vanilla `create()`
    pub fn create(&self) -> ItemStack {
        let mut s = ItemStack::new(self.item, self.count);
        self.apply_patch(&mut s);
        s
    }
    /// vanilla `apply(count, additionalPatch)`: the input's patch, then the template's
    pub fn apply_with(&self, count: i32, base: &ItemStack) -> ItemStack {
        let mut s = ItemStack { item: self.item, count, added: base.added.clone(), removed: base.removed.clone() };
        // the base patch was relative to another item: re-normalize against this item's defaults
        let added = std::mem::take(&mut s.added);
        let removed = std::mem::take(&mut s.removed);
        for c in added {
            match (crate::item::component_type_name(c.type_id), c.value) {
                (Some(n), crate::item::ComponentValue::Nbt(t)) => s.set_component(n, t),
                (_, v) => s.added.push(crate::item::Component { type_id: c.type_id, value: v }),
            }
        }
        for r in removed {
            if let Some(n) = crate::item::component_type_name(r) {
                s.remove_component(n);
            }
        }
        self.apply_patch(&mut s);
        s
    }
}

/// vanilla `CraftingBookCategory`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CraftingCategory {
    Building,
    Redstone,
    Equipment,
    Misc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CookingKind {
    Smelting,
    Blasting,
    Smoking,
    Campfire,
}

impl CookingKind {
    pub fn type_name(self) -> &'static str {
        match self {
            CookingKind::Smelting => "minecraft:smelting",
            CookingKind::Blasting => "minecraft:blasting",
            CookingKind::Smoking => "minecraft:smoking",
            CookingKind::Campfire => "minecraft:campfire_cooking",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Shaped {
    pub width: usize,
    pub height: usize,
    pub ingredients: Vec<Option<Ingredient>>,
    pub symmetrical: bool,
    pub result: Template,
}

#[derive(Clone, Debug)]
pub enum RecipeKind {
    Shaped(Shaped),
    Shapeless {
        ingredients: Vec<Ingredient>,
        result: Template,
    },
    Transmute {
        input: Ingredient,
        material: Ingredient,
        material_count: Ints,
        result_item: Option<i32>,
        result: Template,
        add_material_count: bool,
    },
    Dye {
        target: Ingredient,
        dye: Ingredient,
        result: Template,
    },
    Imbue {
        source: Ingredient,
        material: Ingredient,
        result: Template,
    },
    DecoratedPot {
        back: Ingredient,
        left: Ingredient,
        right: Ingredient,
        front: Ingredient,
        result: Template,
    },
    BannerDuplicate {
        banner: Ingredient,
        result: Template,
    },
    BookCloning {
        source: Ingredient,
        material: Ingredient,
        generations: Ints,
        result: Template,
    },
    RepairItem,
    ShieldDecoration {
        banner: Ingredient,
        target: Ingredient,
        result: Template,
    },
    FireworkRocket {
        shell: Ingredient,
        fuel: Ingredient,
        star: Ingredient,
        result: Template,
    },
    FireworkStar {
        shapes: Vec<(String, Ingredient)>,
        fuel: Ingredient,
        dye: Ingredient,
        trail: Ingredient,
        twinkle: Ingredient,
        result: Template,
    },
    FireworkStarFade {
        target: Ingredient,
        dye: Ingredient,
        result: Template,
    },
    MapExtending {
        map: Ingredient,
        material: Ingredient,
        result_item: Option<i32>,
        result: Template,
    },
    Cooking {
        kind: CookingKind,
        ingredient: Ingredient,
        result: Template,
        experience: f32,
        cooking_time: i32,
    },
    Stonecutting {
        ingredient: Ingredient,
        result: Template,
    },
    SmithingTransform {
        template: Option<Ingredient>,
        base: Ingredient,
        addition: Option<Ingredient>,
        result: Template,
    },
    SmithingTrim {
        template: Ingredient,
        base: Ingredient,
        addition: Ingredient,
        pattern: String,
    },
    Brewing {
        input: PotionIngredient,
        reagent: PotionIngredient,
        output: Template,
    },
}

/// vanilla `PotionIngredient` (item ingredient + optional `potion_contents` potions predicate)
#[derive(Clone, Debug)]
pub struct PotionIngredient {
    pub ingredient: Ingredient,
    /// `potion_contents.potions` (static `minecraft:potion` ids)
    pub potions: Option<IdSet>,
}

impl PotionIngredient {
    fn parse(v: &Value, tags: &Tags) -> PResult<PotionIngredient> {
        let o = obj(v)?;
        let ingredient = ingredient(o.get("item").ok_or("potion ingredient needs item")?, tags)?;
        let mut potions = None;
        if let Some(pc) = o.get("potion_contents") {
            let pc = obj(pc)?;
            if pc.contains_key("effects") {
                return Err("unimplemented: potion_contents.effects in brewing ingredients".into());
            }
            if let Some(p) = pc.get("potions") {
                potions = Some(parse_id_set(p, "minecraft:potion", tags)?);
            }
        }
        Ok(PotionIngredient { ingredient, potions })
    }
    /// vanilla `PotionIngredient.test` (+ `PotionsPredicate.matches`)
    pub fn test(&self, s: &ItemStack) -> bool {
        if !test(&self.ingredient, s) {
            return false;
        }
        let Some(set) = &self.potions else { return true };
        let potion = s
            .component("minecraft:potion_contents")
            .and_then(|t| match &*t {
                Tag::String(p) => Some(p.clone()),
                Tag::Compound(c) => c.get("potion").and_then(|p| p.as_str()).map(str::to_owned),
                _ => None,
            })
            .and_then(|p| mc_data::registries::POTION.id_of(&mc_registry::qualified(&p)));
        potion.is_some_and(|id| set.contains(id))
    }
}

#[derive(Clone, Debug)]
pub struct Recipe {
    pub id: String,
    pub kind: RecipeKind,
    pub group: String,
    pub category: Option<String>,
    pub show_notification: bool,
}

/// vanilla `RecipeType` of a recipe
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecipeType {
    Crafting,
    Cooking(CookingKind),
    Stonecutting,
    Smithing,
    Brewing,
}

impl Recipe {
    pub fn recipe_type(&self) -> RecipeType {
        match &self.kind {
            RecipeKind::Cooking { kind, .. } => RecipeType::Cooking(*kind),
            RecipeKind::Stonecutting { .. } => RecipeType::Stonecutting,
            RecipeKind::SmithingTransform { .. } | RecipeKind::SmithingTrim { .. } => RecipeType::Smithing,
            RecipeKind::Brewing { .. } => RecipeType::Brewing,
            _ => RecipeType::Crafting,
        }
    }
    /// vanilla `isSpecial()` (no recipe book entry): CustomRecipe subclasses and brewing (26.3
    /// `DyeRecipe` / `ImbueRecipe` are `NormalCraftingRecipe`s with displays)
    pub fn is_special(&self) -> bool {
        matches!(
            self.kind,
            RecipeKind::BannerDuplicate { .. }
                | RecipeKind::BookCloning { .. }
                | RecipeKind::RepairItem
                | RecipeKind::ShieldDecoration { .. }
                | RecipeKind::FireworkRocket { .. }
                | RecipeKind::FireworkStar { .. }
                | RecipeKind::FireworkStarFade { .. }
                | RecipeKind::MapExtending { .. }
                | RecipeKind::DecoratedPot { .. }
                | RecipeKind::Brewing { .. }
        )
    }
}

// ---- crafting input --------------------------------------------------------------------------------

/// vanilla `CraftingInput` (trimmed to the occupied rectangle)
#[derive(Clone, Debug)]
pub struct CraftingInput {
    pub width: usize,
    pub height: usize,
    pub items: Vec<ItemStack>,
    pub ingredient_count: usize,
}

/// vanilla `CraftingInput.Positioned`
pub struct Positioned {
    pub input: CraftingInput,
    pub left: usize,
    pub top: usize,
}

impl CraftingInput {
    fn new(width: usize, height: usize, items: Vec<ItemStack>) -> CraftingInput {
        let ingredient_count = items.iter().filter(|s| !s.is_empty()).count();
        CraftingInput { width, height, items, ingredient_count }
    }
    pub fn empty() -> CraftingInput {
        CraftingInput { width: 0, height: 0, items: Vec::new(), ingredient_count: 0 }
    }
    pub fn is_empty(&self) -> bool {
        self.ingredient_count == 0
    }
    /// vanilla `ofPositioned`
    pub fn of_positioned(width: usize, height: usize, items: &[ItemStack]) -> Positioned {
        let empty = || Positioned { input: CraftingInput::empty(), left: 0, top: 0 };
        if width == 0 || height == 0 {
            return empty();
        }
        let (mut left, mut right, mut top, mut bottom) = (width as i32 - 1, 0i32, height as i32 - 1, 0i32);
        for y in 0..height {
            let mut row_empty = true;
            for x in 0..width {
                if !items[x + y * width].is_empty() {
                    left = left.min(x as i32);
                    right = right.max(x as i32);
                    row_empty = false;
                }
            }
            if !row_empty {
                top = top.min(y as i32);
                bottom = bottom.max(y as i32);
            }
        }
        let nw = right - left + 1;
        let nh = bottom - top + 1;
        if nw <= 0 || nh <= 0 {
            return empty();
        }
        let (nw, nh, left, top) = (nw as usize, nh as usize, left as usize, top as usize);
        if nw == width && nh == height {
            return Positioned { input: CraftingInput::new(width, height, items.to_vec()), left, top };
        }
        let mut v = Vec::with_capacity(nw * nh);
        for y in 0..nh {
            for x in 0..nw {
                v.push(items[x + left + (y + top) * width].clone());
            }
        }
        Positioned { input: CraftingInput::new(nw, nh, v), left, top }
    }
    pub fn get(&self, x: usize, y: usize) -> &ItemStack {
        &self.items[x + y * self.width]
    }
    pub fn size(&self) -> usize {
        self.items.len()
    }
}

/// vanilla `Util.isSymmetrical(width, height, list)`
fn is_symmetrical(w: usize, h: usize, ings: &[Option<Ingredient>]) -> bool {
    if w == 1 {
        return true;
    }
    let mid = w / 2;
    for y in 0..h {
        for x in 0..mid {
            if ings[x + y * w] != ings[(w - 1 - x) + y * w] {
                return false;
            }
        }
    }
    true
}

impl Shaped {
    fn matches_flip(&self, input: &CraftingInput, flip: bool) -> bool {
        for y in 0..self.height {
            for x in 0..self.width {
                let e = if flip { &self.ingredients[(self.width - x - 1) + y * self.width] } else { &self.ingredients[x + y * self.width] };
                if !test_opt(e, input.get(x, y)) {
                    return false;
                }
            }
        }
        true
    }
    /// vanilla `ShapedRecipePattern.matches`
    pub fn matches(&self, input: &CraftingInput) -> bool {
        let count = self.ingredients.iter().filter(|i| i.is_some()).count();
        if input.ingredient_count != count || input.width != self.width || input.height != self.height {
            return false;
        }
        (!self.symmetrical && self.matches_flip(input, true)) || self.matches_flip(input, false)
    }
}

/// vanilla `StackedContents.canCraft` for shapeless recipes: a perfect matching between the
/// recipe's ingredients and the input's items.
fn can_match_all(ings: &[Ingredient], items: &[&ItemStack]) -> bool {
    if ings.len() != items.len() {
        return false;
    }
    let n = ings.len();
    let mut item_of_ing: Vec<Option<usize>> = vec![None; n];
    let mut ing_of_item: Vec<Option<usize>> = vec![None; n];
    fn augment(
        i: usize,
        ings: &[Ingredient],
        items: &[&ItemStack],
        seen: &mut [bool],
        ing_of_item: &mut [Option<usize>],
        item_of_ing: &mut [Option<usize>],
    ) -> bool {
        for j in 0..items.len() {
            if seen[j] || !test(&ings[i], items[j]) {
                continue;
            }
            seen[j] = true;
            if ing_of_item[j].is_none_or(|k| augment(k, ings, items, seen, ing_of_item, item_of_ing)) {
                ing_of_item[j] = Some(i);
                item_of_ing[i] = Some(j);
                return true;
            }
        }
        false
    }
    for i in 0..n {
        let mut seen = vec![false; n];
        if !augment(i, ings, items, &mut seen, &mut ing_of_item, &mut item_of_ing) {
            return false;
        }
    }
    true
}

// ---- parsing ---------------------------------------------------------------------------------------

/// vanilla `ShapedRecipePattern.shrink`
fn shrink(pattern: &[String]) -> Vec<String> {
    let first_non = |l: &str| l.chars().take_while(|c| *c == ' ').count();
    let last_non = |l: &str| -> i32 {
        let chars: Vec<char> = l.chars().collect();
        let mut i = chars.len() as i32 - 1;
        while i >= 0 && chars[i as usize] == ' ' {
            i -= 1;
        }
        i
    };
    let (mut left, mut right, mut top, mut bottom) = (usize::MAX, 0i32, 0usize, 0usize);
    for (i, line) in pattern.iter().enumerate() {
        left = left.min(first_non(line));
        let ln = last_non(line);
        right = right.max(ln);
        if ln < 0 {
            if top == i {
                top += 1;
            }
            bottom += 1;
        } else {
            bottom = 0;
        }
    }
    if pattern.len() == bottom {
        return Vec::new();
    }
    let n = pattern.len() - bottom - top;
    (0..n).map(|i| pattern[i + top].chars().skip(left).take((right + 1) as usize - left).collect()).collect()
}

fn parse_shaped(o: &serde_json::Map<String, Value>, tags: &Tags) -> PResult<Shaped> {
    let pattern: Vec<String> = o
        .get("pattern")
        .and_then(|p| p.as_array())
        .ok_or("missing pattern")?
        .iter()
        .map(|l| l.as_str().map(str::to_owned).ok_or("pattern rows must be strings"))
        .collect::<Result<_, _>>()?;
    if pattern.len() > 3 {
        return Err("Invalid pattern: too many rows, 3 is maximum".into());
    }
    if pattern.is_empty() {
        return Err("Invalid pattern: empty pattern not allowed".into());
    }
    let w0 = pattern[0].chars().count();
    for l in &pattern {
        if l.chars().count() > 3 {
            return Err("Invalid pattern: too many columns, 3 is maximum".into());
        }
        if l.chars().count() != w0 {
            return Err("Invalid pattern: each row must be the same width".into());
        }
    }
    let mut key: Vec<(char, Ingredient)> = Vec::new();
    for (k, v) in obj(o.get("key").ok_or("missing key")?)? {
        let mut cs = k.chars();
        let (Some(c), None) = (cs.next(), cs.next()) else {
            return Err(format!("Invalid key entry: '{k}' is an invalid symbol (must be 1 character only)."));
        };
        if c == ' ' {
            return Err("Invalid key entry: ' ' is a reserved symbol.".into());
        }
        key.push((c, ingredient(v, tags)?));
    }
    let shrunk = shrink(&pattern);
    let width = shrunk.first().map(|l| l.chars().count()).unwrap_or(0);
    let height = shrunk.len();
    let mut unused: Vec<char> = key.iter().map(|(c, _)| *c).collect();
    let mut ings = Vec::with_capacity(width * height);
    for line in &shrunk {
        for c in line.chars() {
            if c == ' ' {
                ings.push(None);
            } else {
                let i = key
                    .iter()
                    .find(|(k, _)| *k == c)
                    .map(|(_, i)| i.clone())
                    .ok_or_else(|| format!("Pattern references symbol '{c}' but it's not defined in the key"))?;
                unused.retain(|u| *u != c);
                ings.push(Some(i));
            }
        }
    }
    if !unused.is_empty() {
        return Err(format!("Key defines symbols that aren't used in pattern: {unused:?}"));
    }
    let symmetrical = is_symmetrical(width, height, &ings);
    Ok(Shaped { width, height, ingredients: ings, symmetrical, result: Template::parse(o.get("result").ok_or("missing result")?)? })
}

/// vanilla `TransmuteResult` (`"id"` or `{id?, count, components}`; no id = keep the input item).
/// The returned template's item is a placeholder when the id is absent.
fn transmute_result(r: &Value) -> PResult<(Option<i32>, Template)> {
    match r {
        Value::Object(ro) if ro.get("id").is_none() => {
            let mut ro2 = ro.clone();
            ro2.insert("id".into(), Value::String("minecraft:stone".into()));
            Ok((None, Template::parse(&Value::Object(ro2))?))
        }
        _ => {
            let t = Template::parse(r)?;
            Ok((Some(t.item), t))
        }
    }
}

fn need<'v>(o: &'v serde_json::Map<String, Value>, k: &str) -> PResult<&'v Value> {
    o.get(k).ok_or_else(|| format!("missing field {k}"))
}

pub fn parse_recipe(id: &str, v: &Value, tags: &Tags) -> PResult<Recipe> {
    let o = obj(v)?;
    let ty = mc_registry::qualified(o.get("type").and_then(|t| t.as_str()).ok_or("recipe needs type")?);
    let ing = |k: &str| -> PResult<Ingredient> { ingredient(need(o, k)?, tags) };
    let opt_ing = |k: &str| -> PResult<Option<Ingredient>> { o.get(k).map(|v| ingredient(v, tags)).transpose() };
    let result = || -> PResult<Template> { Template::parse(need(o, "result")?) };
    let kind = match ty.as_str() {
        "minecraft:crafting_shaped" => RecipeKind::Shaped(parse_shaped(o, tags)?),
        "minecraft:crafting_shapeless" => {
            let list = need(o, "ingredients")?.as_array().ok_or("ingredients must be a list")?;
            if list.is_empty() || list.len() > 9 {
                return Err("ingredients must have 1..=9 entries".into());
            }
            RecipeKind::Shapeless { ingredients: list.iter().map(|i| ingredient(i, tags)).collect::<PResult<_>>()?, result: result()? }
        }
        "minecraft:crafting_transmute" => {
            let mc = match o.get("material_count") {
                Some(v) => Ints::parse(v)?,
                None => Ints::exactly(1),
            };
            if mc.min.is_some_and(|m| m < 1) || mc.max.is_some_and(|m| m > 8) {
                return Err("material_count must be within 1..8".into());
            }
            let (result_item, template) = transmute_result(need(o, "result")?)?;
            RecipeKind::Transmute {
                input: ing("input")?,
                material: ing("material")?,
                material_count: mc,
                result_item,
                result: template,
                add_material_count: o.get("add_material_count_to_result").and_then(|b| b.as_bool()).unwrap_or(false),
            }
        }
        "minecraft:crafting_dye" => RecipeKind::Dye { target: ing("target")?, dye: ing("dye")?, result: result()? },
        "minecraft:crafting_imbue" => RecipeKind::Imbue { source: ing("source")?, material: ing("material")?, result: result()? },
        "minecraft:crafting_decorated_pot" => RecipeKind::DecoratedPot {
            back: ing("back")?,
            left: ing("left")?,
            right: ing("right")?,
            front: ing("front")?,
            result: result()?,
        },
        "minecraft:crafting_special_bannerduplicate" => RecipeKind::BannerDuplicate { banner: ing("banner")?, result: result()? },
        "minecraft:crafting_special_bookcloning" => RecipeKind::BookCloning {
            source: ing("source")?,
            material: ing("material")?,
            generations: match o.get("allowed_generations") {
                Some(g) => Ints::parse(g)?,
                None => Ints { min: Some(0), max: Some(1) },
            },
            result: result()?,
        },
        "minecraft:crafting_special_repairitem" => RecipeKind::RepairItem,
        "minecraft:crafting_special_shielddecoration" => {
            RecipeKind::ShieldDecoration { banner: ing("banner")?, target: ing("target")?, result: result()? }
        }
        "minecraft:crafting_special_firework_rocket" => {
            RecipeKind::FireworkRocket { shell: ing("shell")?, fuel: ing("fuel")?, star: ing("star")?, result: result()? }
        }
        "minecraft:crafting_special_firework_star" => {
            let mut shapes = Vec::new();
            for (k, v) in obj(need(o, "shapes")?)? {
                shapes.push((k.clone(), ingredient(v, tags)?));
            }
            RecipeKind::FireworkStar {
                shapes,
                fuel: ing("fuel")?,
                dye: ing("dye")?,
                trail: ing("trail")?,
                twinkle: ing("twinkle")?,
                result: result()?,
            }
        }
        "minecraft:crafting_special_firework_star_fade" => {
            RecipeKind::FireworkStarFade { target: ing("target")?, dye: ing("dye")?, result: result()? }
        }
        "minecraft:crafting_special_mapextending" => {
            let (result_item, result) = transmute_result(need(o, "result")?)?;
            RecipeKind::MapExtending { map: ing("map")?, material: ing("material")?, result_item, result }
        }
        "minecraft:smelting" | "minecraft:blasting" | "minecraft:smoking" | "minecraft:campfire_cooking" => RecipeKind::Cooking {
            kind: match ty.as_str() {
                "minecraft:smelting" => CookingKind::Smelting,
                "minecraft:blasting" => CookingKind::Blasting,
                "minecraft:smoking" => CookingKind::Smoking,
                _ => CookingKind::Campfire,
            },
            ingredient: ing("ingredient")?,
            result: result()?,
            experience: o.get("experience").and_then(|e| e.as_f64()).unwrap_or(0.0) as f32,
            cooking_time: need(o, "cookingtime")?.as_number().map(crate::predicate::num_i32).ok_or("cookingtime must be a number")?,
        },
        "minecraft:stonecutting" => RecipeKind::Stonecutting { ingredient: ing("ingredient")?, result: result()? },
        "minecraft:smithing_transform" => RecipeKind::SmithingTransform {
            template: opt_ing("template")?,
            base: ing("base")?,
            addition: opt_ing("addition")?,
            result: result()?,
        },
        "minecraft:smithing_trim" => RecipeKind::SmithingTrim {
            template: ing("template")?,
            base: ing("base")?,
            addition: ing("addition")?,
            pattern: mc_registry::qualified(need(o, "pattern")?.as_str().ok_or("pattern must be an id")?),
        },
        "minecraft:brewing" => RecipeKind::Brewing {
            input: PotionIngredient::parse(need(o, "input")?, tags)?,
            reagent: PotionIngredient::parse(need(o, "reagent")?, tags)?,
            output: Template::parse(need(o, "output")?)?,
        },
        other => return Err(format!("unknown recipe serializer {other}")),
    };
    Ok(Recipe {
        id: id.to_owned(),
        kind,
        group: o.get("group").and_then(|g| g.as_str()).unwrap_or("").to_owned(),
        category: o.get("category").and_then(|g| g.as_str()).map(str::to_owned),
        show_notification: o.get("show_notification").and_then(|b| b.as_bool()).unwrap_or(true),
    })
}

// ---- manager -----------------------------------------------------------------------------------------

/// vanilla `RecipeManager` / `RecipeMap`
#[derive(Default)]
pub struct RecipeManager {
    /// all recipes in registry (id) order
    pub recipes: Vec<Recipe>,
    /// vanilla `RecipePropertySet`s (`minecraft:smithing_base`, `minecraft:furnace_input`, ...):
    /// sorted item ids
    pub property_sets: std::collections::BTreeMap<String, Vec<u32>>,
}

fn id_order(a: &str, b: &str) -> std::cmp::Ordering {
    let (an, ap) = a.split_once(':').unwrap_or(("minecraft", a));
    let (bn, bp) = b.split_once(':').unwrap_or(("minecraft", b));
    an.cmp(bn).then(ap.cmp(bp))
}

impl RecipeManager {
    pub fn load(source: &dyn mc_registry::ResourceSource, paths: &[String], tags: &Tags) -> (RecipeManager, Vec<String>) {
        let mut recipes = Vec::new();
        let mut errors = Vec::new();
        for p in paths {
            let Some(rest) = p.strip_prefix("data/") else { continue };
            let Some((ns, rel)) = rest.split_once('/') else { continue };
            let Some(id) = rel.strip_prefix("recipe/").and_then(|r| r.strip_suffix(".json")) else { continue };
            let id = format!("{ns}:{id}");
            let parsed = source
                .read(p)
                .ok_or_else(|| "unreadable".to_owned())
                .and_then(|b| serde_json::from_slice::<Value>(&b).map_err(|e| e.to_string()))
                .and_then(|v| parse_recipe(&id, &v, tags));
            match parsed {
                Ok(r) => recipes.push(r),
                Err(e) => errors.push(format!("recipe {id}: {e}")),
            }
        }
        recipes.sort_by(|a, b| id_order(&a.id, &b.id));
        let property_sets = property_sets(&recipes);
        (RecipeManager { recipes, property_sets }, errors)
    }
    /// vanilla `RecipePropertySet.test` (`propertySet(key).test(stack)`)
    pub fn property_set_contains(&self, set: &str, s: &ItemStack) -> bool {
        !s.is_empty() && self.property_sets.get(set).is_some_and(|v| v.binary_search(&(s.item as u32)).is_ok())
    }
    /// The brewing recipe for (input potion, reagent) (vanilla `getRecipeFor(BREWING, ...)`).
    pub fn brewing_recipe_for(&self, input: &ItemStack, reagent: &ItemStack) -> Option<&Recipe> {
        if input.is_empty() && reagent.is_empty() {
            return None;
        }
        self.recipes
            .iter()
            .find(|r| matches!(&r.kind, RecipeKind::Brewing { input: i, reagent: g, .. } if i.test(input) && g.test(reagent)))
    }
    pub fn len(&self) -> usize {
        self.recipes.len()
    }
    /// All recipes in id order.
    pub fn iter(&self) -> impl Iterator<Item = &Recipe> {
        self.recipes.iter()
    }
    pub fn is_empty(&self) -> bool {
        self.recipes.is_empty()
    }
    pub fn by_id(&self, id: &str) -> Option<&Recipe> {
        self.recipes.binary_search_by(|r| id_order(&r.id, id)).ok().map(|i| &self.recipes[i])
    }
    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.recipes.binary_search_by(|r| id_order(&r.id, id)).ok()
    }
    pub fn of_type(&self, t: RecipeType) -> impl Iterator<Item = &Recipe> {
        self.recipes.iter().filter(move |r| r.recipe_type() == t)
    }
    /// vanilla `getRecipeFor(CRAFTING, input, level, hint)`
    pub fn crafting_recipe_for(&self, input: &CraftingInput, hint: Option<&str>) -> Option<&Recipe> {
        if input.is_empty() {
            return None;
        }
        if let Some(h) = hint.and_then(|h| self.by_id(h))
            && h.recipe_type() == RecipeType::Crafting
            && crafting_matches(h, input)
        {
            return Some(h);
        }
        self.of_type(RecipeType::Crafting).find(|r| crafting_matches(r, input))
    }
    /// vanilla `getRecipeFor(<cooking type>, SingleRecipeInput)`
    pub fn cooking_recipe_for(&self, kind: CookingKind, s: &ItemStack, hint: Option<&str>) -> Option<&Recipe> {
        if s.is_empty() {
            return None;
        }
        let m = |r: &&Recipe| matches!(&r.kind, RecipeKind::Cooking { kind: k, ingredient, .. } if *k == kind && test(ingredient, s));
        if let Some(h) = hint.and_then(|h| self.by_id(h))
            && m(&h)
        {
            return Some(h);
        }
        self.recipes.iter().find(m)
    }
    /// `furnace_smelt` (vanilla `SmeltItemFunction`): the smelting result, `None` if none
    pub fn smelt(&self, s: &ItemStack) -> Option<ItemStack> {
        match &self.cooking_recipe_for(CookingKind::Smelting, s, None)?.kind {
            RecipeKind::Cooking { result, .. } => Some(result.create()),
            _ => None,
        }
    }
    /// vanilla `SelectableRecipe` set for the stonecutter: matching recipes in id order
    pub fn stonecutting_for(&self, s: &ItemStack) -> Vec<&Recipe> {
        self.recipes.iter().filter(|r| matches!(&r.kind, RecipeKind::Stonecutting { ingredient, .. } if test(ingredient, s))).collect()
    }
    /// vanilla `getRecipeFor(SMITHING, input)`
    pub fn smithing_recipe_for(&self, template: &ItemStack, base: &ItemStack, addition: &ItemStack) -> Option<&Recipe> {
        if template.is_empty() && base.is_empty() && addition.is_empty() {
            return None;
        }
        self.recipes.iter().find(|r| smithing_matches(r, template, base, addition))
    }
}

/// vanilla `RecipeManager.RECIPE_PROPERTY_SETS` collected over the recipes (id order). Recipes
/// whose placement is impossible are skipped by vanilla only when they are not special; mcrs
/// rejects empty ingredients at parse time, so every loaded recipe contributes.
fn property_sets(recipes: &[Recipe]) -> std::collections::BTreeMap<String, Vec<u32>> {
    let mut sets: std::collections::BTreeMap<String, Vec<u32>> = std::collections::BTreeMap::new();
    let mut add = |name: &str, i: &Ingredient| sets.entry(name.to_owned()).or_default().extend(i.iter());
    for r in recipes {
        match &r.kind {
            RecipeKind::SmithingTransform { template, base, addition, .. } => {
                if let Some(a) = addition {
                    add("minecraft:smithing_addition", a);
                }
                add("minecraft:smithing_base", base);
                if let Some(t) = template {
                    add("minecraft:smithing_template", t);
                }
            }
            RecipeKind::SmithingTrim { template, base, addition, .. } => {
                add("minecraft:smithing_addition", addition);
                add("minecraft:smithing_base", base);
                add("minecraft:smithing_template", template);
            }
            RecipeKind::Cooking { kind, ingredient, .. } => {
                let n = match kind {
                    CookingKind::Smelting => "minecraft:furnace_input",
                    CookingKind::Blasting => "minecraft:blast_furnace_input",
                    CookingKind::Smoking => "minecraft:smoker_input",
                    CookingKind::Campfire => "minecraft:campfire_input",
                };
                add(n, ingredient);
            }
            RecipeKind::Brewing { input, reagent, .. } => {
                add("minecraft:brewing_input", &input.ingredient);
                add("minecraft:brewing_reagent", &reagent.ingredient);
            }
            _ => {}
        }
    }
    for v in sets.values_mut() {
        v.sort_unstable();
        v.dedup();
    }
    sets
}

/// vanilla `SmithingRecipe.matches`
pub fn smithing_matches(r: &Recipe, template: &ItemStack, base: &ItemStack, addition: &ItemStack) -> bool {
    match &r.kind {
        RecipeKind::SmithingTransform { template: t, base: b, addition: a, .. } => {
            test_opt(t, template) && test(b, base) && test_opt(a, addition)
        }
        RecipeKind::SmithingTrim { template: t, base: b, addition: a, .. } => test(t, template) && test(b, base) && test(a, addition),
        _ => false,
    }
}

/// vanilla `SmithingRecipe.assemble`
pub fn smithing_assemble(r: &Recipe, _template: &ItemStack, base: &ItemStack, addition: &ItemStack) -> ItemStack {
    match &r.kind {
        RecipeKind::SmithingTransform { result, .. } => result.apply_with(result.count, base),
        RecipeKind::SmithingTrim { pattern, .. } => {
            // vanilla applyTrim: the addition provides a trim material
            let Some(mat) = addition.component("minecraft:provides_trim_material").map(|t| t.into_owned()) else { return ItemStack::EMPTY };
            let material = match mat {
                Tag::String(s) => s,
                Tag::Compound(c) => match c.get("material").and_then(|m| m.as_str()) {
                    Some(m) => m.to_owned(),
                    None => return ItemStack::EMPTY,
                },
                _ => return ItemStack::EMPTY,
            };
            let mut trim = Compound::new();
            trim.insert("material".into(), Tag::String(material));
            trim.insert("pattern".into(), Tag::String(pattern.clone()));
            let new = Tag::Compound(trim);
            if base.component("minecraft:trim").is_some_and(|t| crate::item::json_nbt::nbt_eq(&t, &new)) {
                return ItemStack::EMPTY;
            }
            let mut out = base.copy_with_count(1);
            out.set_component("minecraft:trim", new);
            out
        }
        _ => ItemStack::EMPTY,
    }
}

fn dye_color(s: &ItemStack) -> Option<usize> {
    let t = s.component("minecraft:dye")?;
    let name = t.as_str()?;
    crate::item::components::DYE_COLORS.iter().position(|d| *d == name)
}

/// vanilla `DyeColor.textureDiffuseColor` (opaque)
const DYE_DIFFUSE: [u32; 16] = [
    16383998, 16351261, 13061821, 3847130, 16701501, 8439583, 15961002, 4673362, 10329495, 1481884, 8991416, 3949738, 8606770, 6192150,
    11546150, 1908001,
];
/// vanilla `DyeColor.fireworkColor`
const DYE_FIREWORK: [i32; 16] = [
    15790320, 15435844, 12801229, 6719955, 14602026, 4312372, 14188952, 4408131, 11250603, 2651799, 8073150, 2437522, 5320730, 3887386,
    11743532, 1973019,
];

/// vanilla `DyedItemColor.applyDyes`
pub fn apply_dyes(current: Option<i32>, dyes: &[usize]) -> i32 {
    let (mut r, mut g, mut b, mut intensity, mut n) = (0i32, 0i32, 0i32, 0i32, 0i32);
    if let Some(c) = current {
        let (cr, cg, cb) = ((c >> 16) & 255, (c >> 8) & 255, c & 255);
        intensity += cr.max(cg.max(cb));
        r += cr;
        g += cg;
        b += cb;
        n += 1;
    }
    for d in dyes {
        let c = (DYE_DIFFUSE[*d] | 0xFF00_0000) as i32;
        let (cr, cg, cb) = ((c >> 16) & 255, (c >> 8) & 255, c & 255);
        intensity += cr.max(cg.max(cb));
        r += cr;
        g += cg;
        b += cb;
        n += 1;
    }
    let (r, g, b) = (r / n, g / n, b / n);
    // vanilla quirk: integer division before the float conversion
    let avg = (intensity / n) as f32;
    let res = r.max(g.max(b)) as f32;
    let ch = |v: i32| crate::loot::java_d2i(((v as f32 * avg) / res) as f64);
    (ch(r) & 255) << 16 | (ch(g) & 255) << 8 | (ch(b) & 255)
}

/// Color of a banner item (vanilla `BannerItem.getColor`: the dye prefix of the item id).
fn banner_color(s: &ItemStack) -> Option<usize> {
    if !crate::block::registry::item_is_instance(s.item, "BannerItem") {
        return None;
    }
    let name = s.item_name().strip_prefix("minecraft:")?.strip_suffix("_banner")?;
    crate::item::components::DYE_COLORS.iter().position(|d| *d == name)
}

fn pattern_layer_count(s: &ItemStack) -> usize {
    s.component("minecraft:banner_patterns").and_then(|t| t.as_list().map(|l| l.len())).unwrap_or(0)
}

fn written_generation(s: &ItemStack) -> Option<i32> {
    let t = s.component("minecraft:written_book_content")?;
    Some(t.as_compound().and_then(|c| c.get("generation")).and_then(|g| g.as_i32()).unwrap_or(0))
}

fn firework_shape<'a>(shapes: &'a [(String, Ingredient)], s: &ItemStack) -> Option<&'a str> {
    shapes.iter().find(|(_, i)| test(i, s)).map(|(n, _)| n.as_str())
}

/// vanilla `Recipe.matches(CraftingInput, level)` for crafting recipes
pub fn crafting_matches(r: &Recipe, input: &CraftingInput) -> bool {
    let items = || input.items.iter().filter(|s| !s.is_empty());
    match &r.kind {
        RecipeKind::Shaped(p) => p.matches(input),
        RecipeKind::Shapeless { ingredients, .. } => {
            if input.ingredient_count != ingredients.len() {
                return false;
            }
            if input.size() == 1 && ingredients.len() == 1 {
                return test(&ingredients[0], &input.items[0]);
            }
            let v: Vec<&ItemStack> = items().collect();
            can_match_all(ingredients, &v)
        }
        RecipeKind::Transmute { input: inp, material, material_count, result_item, result, add_material_count } => {
            let min = material_count.min.unwrap_or(1);
            let max = material_count.max.unwrap_or(8);
            let n = input.ingredient_count as i32;
            if n < min + 1 || n > max + 1 {
                return false;
            }
            let mut found: Option<&ItemStack> = None;
            let mut mats = 0;
            for s in items() {
                if test(inp, s) {
                    if found.is_some() {
                        return false;
                    }
                    found = Some(s);
                } else if test(material, s) {
                    mats += 1;
                    if mats > max {
                        return false;
                    }
                } else {
                    return false;
                }
            }
            let Some(found) = found else { return false };
            if !material_count.matches(mats) {
                return false;
            }
            let size = if *add_material_count { mats + result.count } else { result.count };
            if size != 1 {
                return true;
            }
            let t = Template { item: result_item.unwrap_or(found.item), ..result.clone() };
            let out = t.apply_with(t.count, found);
            !(out.is_empty() || crate::item::same_item_same_components(found, &out))
        }
        RecipeKind::Dye { target, dye, .. } => {
            if input.ingredient_count < 2 {
                return false;
            }
            let (mut has_t, mut has_d) = (false, false);
            for s in items() {
                if test(target, s) {
                    if has_t {
                        return false;
                    }
                    has_t = true;
                } else if test(dye, s) && s.has_component("minecraft:dye") {
                    has_d = true;
                } else {
                    return false;
                }
            }
            has_d && has_t
        }
        RecipeKind::Imbue { source, material, .. } => {
            if input.width != 3 || input.height != 3 || input.ingredient_count != 9 {
                return false;
            }
            for y in 0..3 {
                for x in 0..3 {
                    let s = input.get(x, y);
                    let i = if x == 1 && y == 1 { source } else { material };
                    if s.is_empty() || !test(i, s) {
                        return false;
                    }
                }
            }
            true
        }
        RecipeKind::DecoratedPot { back, left, right, front, .. } => {
            input.width == 3
                && input.height == 3
                && input.ingredient_count == 4
                && test(back, input.get(1, 0))
                && test(left, input.get(0, 1))
                && test(right, input.get(2, 1))
                && test(front, input.get(1, 2))
        }
        RecipeKind::BannerDuplicate { banner, .. } => {
            if input.ingredient_count != 2 {
                return false;
            }
            let (mut color, mut has_t, mut has_s) = (None, false, false);
            for s in items() {
                if !test(banner, s) {
                    return false;
                }
                let Some(c) = banner_color(s) else { return false };
                match color {
                    None => color = Some(c),
                    Some(x) if x != c => return false,
                    _ => {}
                }
                let n = pattern_layer_count(s);
                if n > 6 {
                    return false;
                }
                if n > 0 {
                    if has_s {
                        return false;
                    }
                    has_s = true;
                } else {
                    if has_t {
                        return false;
                    }
                    has_t = true;
                }
            }
            has_s && has_t
        }
        RecipeKind::BookCloning { source, material, generations, .. } => {
            if input.ingredient_count < 2 {
                return false;
            }
            let (mut has_m, mut has_s) = (false, false);
            for s in items() {
                if test(source, s) {
                    let Some(g) = written_generation(s) else { return false };
                    if !generations.matches(g) || has_s {
                        return false;
                    }
                    has_s = true;
                } else if test(material, s) {
                    has_m = true;
                } else {
                    return false;
                }
            }
            has_s && has_m
        }
        RecipeKind::RepairItem => repair_pair(input).is_some(),
        RecipeKind::ShieldDecoration { banner, target, .. } => {
            if input.ingredient_count != 2 {
                return false;
            }
            let (mut has_t, mut has_b) = (false, false);
            for s in items() {
                if test(banner, s) && crate::block::registry::item_is_instance(s.item, "BannerItem") {
                    if has_b {
                        return false;
                    }
                    has_b = true;
                } else {
                    if !test(target, s) || has_t {
                        return false;
                    }
                    if pattern_layer_count(s) > 0 {
                        return false;
                    }
                    has_t = true;
                }
            }
            has_t && has_b
        }
        RecipeKind::FireworkRocket { shell, fuel, star, .. } => {
            if input.ingredient_count < 2 {
                return false;
            }
            let (mut has_shell, mut fuels) = (false, 0);
            for s in items() {
                if test(shell, s) {
                    if has_shell {
                        return false;
                    }
                    has_shell = true;
                } else if test(fuel, s) {
                    fuels += 1;
                    if fuels > 3 {
                        return false;
                    }
                } else if !test(star, s) {
                    return false;
                }
            }
            has_shell && fuels >= 1
        }
        RecipeKind::FireworkStar { shapes, fuel, dye, trail, twinkle, .. } => {
            if input.ingredient_count < 2 {
                return false;
            }
            let (mut f, mut d, mut sh, mut tr, mut tw) = (false, false, false, false, false);
            for s in items() {
                if test(twinkle, s) {
                    if tw {
                        return false;
                    }
                    tw = true;
                } else if test(trail, s) {
                    if tr {
                        return false;
                    }
                    tr = true;
                } else if test(fuel, s) {
                    if f {
                        return false;
                    }
                    f = true;
                } else if test(dye, s) && s.has_component("minecraft:dye") {
                    d = true;
                } else {
                    if firework_shape(shapes, s).is_none() || sh {
                        return false;
                    }
                    sh = true;
                }
            }
            f && d
        }
        RecipeKind::FireworkStarFade { target, dye, .. } => {
            if input.ingredient_count < 2 {
                return false;
            }
            let (mut d, mut t) = (false, false);
            for s in items() {
                if test(dye, s) && s.has_component("minecraft:dye") {
                    d = true;
                } else {
                    if !test(target, s) || t {
                        return false;
                    }
                    t = true;
                }
            }
            t && d
        }
        RecipeKind::MapExtending { .. } => {
            crate::predicate::warn_once("map extending recipe (map saved data is not modelled)");
            false
        }
        _ => false,
    }
}

/// vanilla `RepairItemRecipe.canCombine` + `getItemsToCombine`
fn repair_pair(input: &CraftingInput) -> Option<(&ItemStack, &ItemStack)> {
    if input.ingredient_count != 2 {
        return None;
    }
    let mut first: Option<&ItemStack> = None;
    for s in input.items.iter().filter(|s| !s.is_empty()) {
        match first {
            None => first = Some(s),
            Some(f) => return can_combine(f, s).then_some((f, s)),
        }
    }
    None
}

fn can_combine(a: &ItemStack, b: &ItemStack) -> bool {
    // vanilla: same item, count 1 each, both have max_damage and damage, repairable-by-crafting
    a.item == b.item
        && a.count == 1
        && b.count == 1
        && a.has_component("minecraft:max_damage")
        && b.has_component("minecraft:max_damage")
        && a.has_component("minecraft:damage")
        && b.has_component("minecraft:damage")
}

/// vanilla `Recipe.assemble(CraftingInput)` for crafting recipes
pub fn crafting_assemble(r: &Recipe, input: &CraftingInput, res: &crate::item::resources::Resources) -> ItemStack {
    let items = || input.items.iter().filter(|s| !s.is_empty());
    match &r.kind {
        RecipeKind::Shaped(p) => p.result.create(),
        RecipeKind::Shapeless { result, .. } => result.create(),
        RecipeKind::Transmute { input: inp, material, result_item, result, add_material_count, .. } => {
            let mut mats = 0;
            let mut base = ItemStack::EMPTY;
            for s in items() {
                if test(inp, s) {
                    base = s.clone();
                    if !*add_material_count {
                        break;
                    }
                } else if test(material, s) {
                    mats += 1;
                }
            }
            if base.is_empty() {
                return ItemStack::EMPTY;
            }
            let extra = if *add_material_count { mats } else { 0 };
            let t = Template { item: result_item.unwrap_or(base.item), ..result.clone() };
            t.apply_with(t.count + extra, &base)
        }
        RecipeKind::Dye { target, dye, result } => {
            let mut dyes = Vec::new();
            let mut tgt: Option<&ItemStack> = None;
            for s in items() {
                if test(target, s) {
                    if tgt.is_some() {
                        return ItemStack::EMPTY;
                    }
                    tgt = Some(s);
                } else if test(dye, s) {
                    dyes.push(dye_color(s).unwrap_or(0));
                } else {
                    return ItemStack::EMPTY;
                }
            }
            let Some(tgt) = tgt else { return ItemStack::EMPTY };
            if dyes.is_empty() {
                return ItemStack::EMPTY;
            }
            let cur = tgt.component("minecraft:dyed_color").and_then(|t| match &*t {
                Tag::Compound(c) => c.get("rgb").and_then(|v| v.as_i32()),
                other => other.as_i32(),
            });
            let rgb = apply_dyes(cur, &dyes);
            let mut out = result.apply_with(result.count, tgt);
            out.set_component("minecraft:dyed_color", Tag::Int(rgb));
            out
        }
        RecipeKind::Imbue { result, .. } => {
            let src = input.get(1, 1);
            let mut out = result.create();
            match src.component("minecraft:potion_contents") {
                Some(p) => out.set_component("minecraft:potion_contents", p.into_owned()),
                None => out.remove_component("minecraft:potion_contents"),
            }
            out
        }
        RecipeKind::DecoratedPot { result, .. } => {
            // vanilla PotDecorations {back, left, right, front} of ItemStackTemplate.fromNonEmptyStack(input, 1)
            let side = |s: &ItemStack| -> Option<Tag> {
                if s.is_empty() {
                    return None;
                }
                let mut c = s.copy_with_count(1).to_nbt()?;
                c.shift_remove("count");
                Some(Tag::Compound(c))
            };
            let mut deco = Compound::new();
            for (k, s) in [("back", input.get(1, 0)), ("left", input.get(0, 1)), ("right", input.get(2, 1)), ("front", input.get(1, 2))] {
                if let Some(t) = side(s) {
                    deco.insert(k.into(), t);
                }
            }
            let mut out = result.create();
            out.set_component("minecraft:pot_decorations", Tag::Compound(deco));
            out
        }
        RecipeKind::BannerDuplicate { result, .. } => {
            for s in items() {
                let n = pattern_layer_count(s);
                if n > 0 && n <= 6 {
                    return result.apply_with(result.count, s);
                }
            }
            ItemStack::EMPTY
        }
        RecipeKind::BookCloning { source, material, result, .. } => {
            let (mut count, mut src): (i32, Option<&ItemStack>) = (0, None);
            for s in items() {
                if test(source, s) && s.has_component("minecraft:written_book_content") {
                    if src.is_some() {
                        return ItemStack::EMPTY;
                    }
                    src = Some(s);
                } else if test(material, s) {
                    count += 1;
                } else {
                    return ItemStack::EMPTY;
                }
            }
            let Some(src) = src else { return ItemStack::EMPTY };
            let Some(Tag::Compound(mut content)) = src.component("minecraft:written_book_content").map(|t| t.into_owned()) else {
                return ItemStack::EMPTY;
            };
            let g = content.get("generation").and_then(|g| g.as_i32()).unwrap_or(0);
            content.insert("generation".into(), Tag::Int(g + 1));
            let mut out = result.apply_with(result.count + count - 1, src);
            out.set_component("minecraft:written_book_content", Tag::Compound(content));
            out
        }
        RecipeKind::RepairItem => {
            let Some((a, b)) = repair_pair(input) else { return ItemStack::EMPTY };
            let durability = a.max_damage().max(b.max_damage());
            let r1 = a.max_damage() - a.damage_value();
            let r2 = b.max_damage() - b.damage_value();
            let remaining = r1 + r2 + durability * 5 / 100;
            let mut out = ItemStack::new(a.item, 1);
            out.set_component("minecraft:max_damage", Tag::Int(durability));
            out.set_damage_value((durability - remaining).max(0));
            let ea = crate::predicate::enchantment_levels(a.component(crate::enchant::component_type(a)).as_deref());
            let eb = crate::predicate::enchantment_levels(b.component(crate::enchant::component_type(b)).as_deref());
            let curse_ids = res.enchantment_tag("minecraft:curse");
            crate::enchant::update_enchantments(&mut out, |l| {
                let mut keys: Vec<&String> = ea.iter().map(|(k, _)| k).collect();
                for (k, _) in &eb {
                    if !keys.contains(&k) {
                        keys.push(k);
                    }
                }
                for k in keys {
                    if curse_ids.contains(k) {
                        let la = ea.iter().find(|(x, _)| x == k).map(|(_, l)| *l).unwrap_or(0);
                        let lb = eb.iter().find(|(x, _)| x == k).map(|(_, l)| *l).unwrap_or(0);
                        crate::enchant::set_level(l, k, la.max(lb));
                    }
                }
            });
            out
        }
        RecipeKind::ShieldDecoration { banner, target, result } => {
            let mut patterns: Option<Tag> = None;
            let mut base_color = 0usize;
            let mut tgt = ItemStack::EMPTY;
            for s in items() {
                if test(banner, s) {
                    if let Some(c) = banner_color(s) {
                        patterns = s.component("minecraft:banner_patterns").map(|t| t.into_owned());
                        base_color = c;
                    } else if test(target, s) {
                        tgt = s.clone();
                    }
                } else if test(target, s) {
                    tgt = s.clone();
                }
            }
            let mut out = result.apply_with(result.count, &tgt);
            match patterns {
                Some(p) => out.set_component("minecraft:banner_patterns", p),
                None => out.remove_component("minecraft:banner_patterns"),
            }
            out.set_component("minecraft:base_color", Tag::String(crate::item::components::DYE_COLORS[base_color].to_owned()));
            out
        }
        RecipeKind::FireworkRocket { fuel, star, result, .. } => {
            let mut explosions = Vec::new();
            let mut fuels = 0i8;
            for s in items() {
                if test(fuel, s) {
                    fuels += 1;
                } else if test(star, s)
                    && let Some(e) = s.component("minecraft:firework_explosion")
                {
                    explosions.push(e.into_owned());
                }
            }
            let mut fw = Compound::new();
            if fuels != 0 {
                fw.insert("flight_duration".into(), Tag::Byte(fuels));
            }
            if !explosions.is_empty() {
                fw.insert("explosions".into(), Tag::List(List::from_tags(explosions)));
            }
            let mut out = result.create();
            out.set_component("minecraft:fireworks", Tag::Compound(fw));
            out
        }
        RecipeKind::FireworkStar { shapes, dye, trail, twinkle, result, .. } => {
            let mut shape = "small_ball".to_owned();
            let (mut tw, mut tr) = (false, false);
            let mut colors = Vec::new();
            for s in items() {
                if let Some(sh) = firework_shape(shapes, s) {
                    shape = sh.to_owned();
                } else if test(twinkle, s) {
                    tw = true;
                } else if test(trail, s) {
                    tr = true;
                } else if test(dye, s) {
                    colors.push(DYE_FIREWORK[dye_color(s).unwrap_or(0)]);
                }
            }
            let mut out = result.create();
            out.set_component("minecraft:firework_explosion", explosion_nbt(&shape, &colors, &[], tr, tw));
            out
        }
        RecipeKind::FireworkStarFade { target, dye, result } => {
            let mut fades = Vec::new();
            let mut tgt: Option<&ItemStack> = None;
            for s in input.items.iter() {
                if test(dye, s) {
                    fades.push(DYE_FIREWORK[dye_color(s).unwrap_or(0)]);
                } else if test(target, s) {
                    tgt = Some(s);
                }
            }
            let Some(tgt) = tgt else { return ItemStack::EMPTY };
            if fades.is_empty() {
                return ItemStack::EMPTY;
            }
            let mut out = result.apply_with(result.count, tgt);
            let mut e = match out.component("minecraft:firework_explosion").map(|t| t.into_owned()) {
                Some(Tag::Compound(c)) => c,
                _ => explosion_nbt("small_ball", &[], &[], false, false).as_compound().cloned().unwrap_or_default(),
            };
            // vanilla COLOR_LIST_CODEC = Codec.INT.listOf() → an int list tag
            e.insert("fade_colors".into(), Tag::List(List::Int(fades)));
            out.set_component("minecraft:firework_explosion", Tag::Compound(e));
            out
        }
        _ => ItemStack::EMPTY,
    }
}

fn explosion_nbt(shape: &str, colors: &[i32], fades: &[i32], trail: bool, twinkle: bool) -> Tag {
    let mut c = Compound::new();
    c.insert("shape".into(), Tag::String(shape.to_owned()));
    if !colors.is_empty() {
        c.insert("colors".into(), Tag::List(List::Int(colors.to_vec())));
    }
    if !fades.is_empty() {
        c.insert("fade_colors".into(), Tag::List(List::Int(fades.to_vec())));
    }
    if trail {
        c.insert("has_trail".into(), Tag::Byte(1));
    }
    if twinkle {
        c.insert("has_twinkle".into(), Tag::Byte(1));
    }
    Tag::Compound(c)
}

/// Item crafting remainder (vanilla `Item.craftRemainder`, set for five items in 26.3).
pub fn crafting_remainder(item_name: &str) -> Option<&'static str> {
    Some(match item_name {
        "minecraft:water_bucket" | "minecraft:lava_bucket" | "minecraft:milk_bucket" => "minecraft:bucket",
        "minecraft:dragon_breath" | "minecraft:honey_bottle" => "minecraft:glass_bottle",
        _ => return None,
    })
}

/// vanilla `Recipe.getRemainingItems(CraftingInput)`
pub fn crafting_remaining(r: &Recipe, input: &CraftingInput) -> Vec<ItemStack> {
    let mut out = vec![ItemStack::EMPTY; input.size()];
    let rem = |s: &ItemStack| crafting_remainder(s.item_name()).and_then(|n| ItemStack::of(n, 1));
    match &r.kind {
        RecipeKind::BookCloning { .. } => {
            for (i, s) in input.items.iter().enumerate() {
                if let Some(x) = rem(s) {
                    out[i] = x;
                } else if s.has_component("minecraft:written_book_content") {
                    out[i] = s.copy_with_count(1);
                    break;
                }
            }
        }
        RecipeKind::BannerDuplicate { .. } => {
            for (i, s) in input.items.iter().enumerate() {
                if s.is_empty() {
                    continue;
                }
                if let Some(x) = rem(s) {
                    out[i] = x;
                } else if pattern_layer_count(s) > 0 {
                    out[i] = s.copy_with_count(1);
                }
            }
        }
        _ => {
            for (i, s) in input.items.iter().enumerate() {
                if !s.is_empty()
                    && let Some(x) = rem(s)
                {
                    out[i] = x;
                }
            }
        }
    }
    out
}

impl crate::item::resources::Resources {
    /// Enchantment tag members (qualified names).
    pub fn enchantment_tag(&self, tag: &str) -> Vec<String> {
        self.enchantment_tags.get(&mc_registry::qualified(tag.trim_start_matches('#'))).cloned().unwrap_or_default()
    }
}

pub mod brewing;
pub mod furnace;

#[cfg(test)]
mod tests;
