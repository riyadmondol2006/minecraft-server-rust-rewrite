//! Container menus (vanilla `AbstractContainerMenu`, `Slot`, `RemoteSlot`, `DataSlot`,
//! `ContainerSynchronizer` of `ServerPlayer`) and every vanilla menu type.
//!
//! OWNERSHIP: agent C (inventories / crafting / recipes / loot).
//!
//! A [`Menu`] is a list of [`Slot`]s, each pointing into a container: the player's own storage
//! (`Player.inventory`, see [`inventory`]), a block entity's item list, or a container owned by
//! the menu ([`Source::Local`]: crafting grids, anvil inputs, result containers). Clicks run the
//! literal port of `AbstractContainerMenu.doClick` ([`click`]); synchronisation keeps vanilla's
//! remote slot state (exact stacks after a send, the client's `HashedStack` after a click), the
//! remote data slots and the state id, so the packets equal vanilla's for the same inputs.
//!
//! Per-kind behaviour (vanilla subclasses) lives next to its menu: [`crafting`], [`combiner`]
//! (anvil, smithing), [`enchanting`], [`station`] (grindstone, stonecutter, cartography, loom),
//! [`furnace`], [`brewing`], [`beacon`], [`container`] (hopper, dispenser, shulker box, barrel),
//! [`crafter`], [`lectern`]. The merchant (villager trading) menu is not implemented yet.
//!
//! Lifetime: `Player.inventory_menu` always exists (container id 0); an open container lives in
//! `Player.container_menu`. Code that runs a click takes the menu out of the player
//! ([`Player::take_menu`]) and puts it back afterwards.

pub mod beacon;
pub mod blocks;
pub mod brewing;
pub mod chest;
pub mod click;
pub mod combiner;
pub mod container;
pub mod crafter;
pub mod crafting;
pub mod enchanting;
pub mod furnace;
pub mod inventory;
pub mod lectern;
pub mod merchant;
pub mod packets;
pub mod station;

use std::cell::{Cell, RefCell};

use mc_protocol::packets::play::{self, HashedStack};
use mc_protocol::types::BlockPos;

use crate::game::ctx::Ctx;
use crate::game::player::{OFFHAND_SLOT, Player};
use crate::item::{ItemStack, hash};
use crate::recipe::CookingKind;

/// Equipment slot of armor slots (vanilla EquipmentSlot, humanoid armor).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArmorPiece {
    Head,
    Chest,
    Legs,
    Feet,
}

impl ArmorPiece {
    pub fn name(self) -> &'static str {
        match self {
            ArmorPiece::Head => "head",
            ArmorPiece::Chest => "chest",
            ArmorPiece::Legs => "legs",
            ArmorPiece::Feet => "feet",
        }
    }
}

/// Where a slot's item lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// `Player.inventory[i]` (InventoryMenu storage index)
    Player(usize),
    /// item `i` of the block entity at `pos`
    BlockEntity(BlockPos, usize),
    /// item `i` of a container owned by the menu (crafting table grid/result, anvil inputs, ...)
    Local(usize),
}

/// `mayPlace` restrictions of vanilla `Slot` subclasses / anonymous slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    /// EnchantmentMenu slot 0 (any item, max stack 1)
    EnchantItem,
    /// EnchantmentMenu slot 1 (`lapis_lazuli`)
    Lapis,
    /// GrindstoneMenu inputs (damageable or enchanted)
    Grindstone,
    /// CartographyTableMenu slot 0 (`map_id` component)
    CartographyMap,
    /// CartographyTableMenu slot 1 (paper, map, glass pane)
    CartographyAdditional,
    /// LoomMenu slots
    LoomBanner,
    LoomDye,
    LoomPattern,
    /// SmithingMenu inputs (recipe property sets)
    SmithingTemplate,
    SmithingBase,
    SmithingAddition,
    /// BrewingStandMenu slots
    BrewingPotion,
    BrewingIngredient,
    BrewingFuel,
    /// BeaconMenu.PaymentSlot (`beacon_payment_items`, max 1)
    BeaconPayment,
    /// ShulkerBoxSlot (no items that cannot go into shulker boxes)
    ShulkerBox,
    /// CrafterSlot (disabled slots refuse items)
    Crafter,
}

/// Slot behaviour (vanilla `Slot` subclasses).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotKind {
    Normal,
    /// vanilla ArmorSlot (max stack 1, equippable check, binding curse)
    Armor(ArmorPiece),
    /// vanilla InventoryMenu offhand slot
    Offhand,
    /// vanilla ResultSlot (crafting output; never accepts items)
    CraftResult,
    /// an output slot over a `ResultContainer` (anvil, smithing, grindstone, stonecutter, loom,
    /// cartography): never accepts items, removal takes the whole stack, `onTake` per menu
    Result,
    /// vanilla FurnaceFuelSlot
    FurnaceFuel,
    /// vanilla FurnaceResultSlot
    FurnaceResult,
    /// vanilla NonInteractiveResultSlot (crafter preview)
    Display,
    /// a slot with a `mayPlace` restriction
    Filter(Filter),
}

#[derive(Clone, Copy, Debug)]
pub struct Slot {
    pub source: Source,
    pub kind: SlotKind,
}

impl Slot {
    pub fn local(i: usize, kind: SlotKind) -> Slot {
        Slot { source: Source::Local(i), kind }
    }
    pub fn be(pos: BlockPos, i: usize, kind: SlotKind) -> Slot {
        Slot { source: Source::BlockEntity(pos, i), kind }
    }
}

/// vanilla RemoteSlot.Synchronized
#[derive(Clone, Debug)]
enum Remote {
    Unknown,
    Stack(ItemStack),
    Hashed(Option<HashedStack>),
}

/// Block entity backed containers that open generic menus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainerType {
    /// BarrelBlockEntity → ChestMenu.threeRows
    Barrel,
    /// ShulkerBoxBlockEntity → ShulkerBoxMenu
    ShulkerBox,
    /// HopperBlockEntity → HopperMenu
    Hopper,
    /// DispenserBlockEntity / DropperBlockEntity → DispenserMenu
    Dispenser,
}

/// What kind of menu (and how to open it on the client).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKind {
    Inventory,
    /// vanilla ChestMenu (`rows` × 9 container slots from one or two chests)
    Chest {
        rows: u8,
        first: BlockPos,
        second: Option<BlockPos>,
    },
    /// vanilla CraftingMenu (crafting table at `pos`; grid and result are menu-local)
    Crafting {
        pos: BlockPos,
    },
    /// hopper / dispenser / dropper / shulker box / barrel
    Container {
        ty: ContainerType,
        pos: BlockPos,
    },
    /// vanilla FurnaceMenu / SmokerMenu / BlastFurnaceMenu
    Furnace {
        kind: CookingKind,
        pos: BlockPos,
    },
    Brewing {
        pos: BlockPos,
    },
    Beacon {
        pos: BlockPos,
    },
    Anvil {
        pos: BlockPos,
    },
    Smithing {
        pos: BlockPos,
    },
    Enchanting {
        pos: BlockPos,
    },
    Grindstone {
        pos: BlockPos,
    },
    Stonecutter {
        pos: BlockPos,
    },
    Loom {
        pos: BlockPos,
    },
    Cartography {
        pos: BlockPos,
    },
    Crafter {
        pos: BlockPos,
    },
    Lectern {
        pos: BlockPos,
    },
    /// vanilla MerchantMenu (the villager's network id; payment / result slots are menu-local)
    Merchant {
        villager: i32,
    },
}

impl MenuKind {
    /// `minecraft:menu` registry name
    pub fn menu_type(self) -> Option<&'static str> {
        Some(match self {
            MenuKind::Inventory => return None,
            MenuKind::Crafting { .. } => "minecraft:crafting",
            MenuKind::Chest { rows, .. } => match rows {
                1 => "minecraft:generic_9x1",
                2 => "minecraft:generic_9x2",
                3 => "minecraft:generic_9x3",
                4 => "minecraft:generic_9x4",
                5 => "minecraft:generic_9x5",
                _ => "minecraft:generic_9x6",
            },
            MenuKind::Container { ty, .. } => match ty {
                ContainerType::Barrel => "minecraft:generic_9x3",
                ContainerType::ShulkerBox => "minecraft:shulker_box",
                ContainerType::Hopper => "minecraft:hopper",
                ContainerType::Dispenser => "minecraft:generic_3x3",
            },
            MenuKind::Furnace { kind, .. } => match kind {
                CookingKind::Blasting => "minecraft:blast_furnace",
                CookingKind::Smoking => "minecraft:smoker",
                _ => "minecraft:furnace",
            },
            MenuKind::Brewing { .. } => "minecraft:brewing_stand",
            MenuKind::Beacon { .. } => "minecraft:beacon",
            MenuKind::Anvil { .. } => "minecraft:anvil",
            MenuKind::Smithing { .. } => "minecraft:smithing",
            MenuKind::Enchanting { .. } => "minecraft:enchantment",
            MenuKind::Grindstone { .. } => "minecraft:grindstone",
            MenuKind::Stonecutter { .. } => "minecraft:stonecutter",
            MenuKind::Merchant { .. } => "minecraft:merchant",
            MenuKind::Loom { .. } => "minecraft:loom",
            MenuKind::Cartography { .. } => "minecraft:cartography_table",
            MenuKind::Crafter { .. } => "minecraft:crafter_3x3",
            MenuKind::Lectern { .. } => "minecraft:lectern",
        })
    }
    /// Number of vanilla data slots (`addDataSlot` calls).
    pub fn data_count(self) -> usize {
        match self {
            MenuKind::Furnace { .. } => 4,
            MenuKind::Brewing { .. } => 2,
            MenuKind::Beacon { .. } => 3,
            MenuKind::Anvil { .. }
            | MenuKind::Smithing { .. }
            | MenuKind::Stonecutter { .. }
            | MenuKind::Loom { .. }
            | MenuKind::Lectern { .. } => 1,
            MenuKind::Enchanting { .. } => 10,
            MenuKind::Crafter { .. } => 10,
            _ => 0,
        }
    }
}

/// Per-menu state of the vanilla subclasses (fields of `AnvilMenu`, `EnchantmentMenu`, ...).
#[derive(Debug, Default)]
pub struct MenuState {
    // AnvilMenu
    pub item_name: Option<String>,
    pub cost: i32,
    pub repair_item_count_cost: i32,
    pub only_renaming: bool,
    // EnchantmentMenu
    pub enchantment_seed: i32,
    pub costs: [i32; 3],
    pub enchant_clue: [i32; 3],
    pub level_clue: [i32; 3],
    // StonecutterMenu / LoomMenu
    pub selected: i32,
    /// stonecutter: recipe ids for the current input (vanilla `recipesForInput`)
    pub recipes: Vec<String>,
    /// stonecutter: vanilla `input` (last seen input copy)
    pub last_input: ItemStack,
    /// stonecutter / cartography / loom: vanilla `lastSoundTime`
    pub last_sound_time: i64,
    /// loom: selectable pattern ids (vanilla `selectablePatterns`)
    pub patterns: Vec<String>,
    // SmithingMenu
    pub has_recipe_error: i32,
    // MerchantMenu / MerchantContainer: active offer index, selection hint, future xp
    pub merchant_active: Option<usize>,
    pub merchant_hint: i32,
    pub merchant_future_xp: i32,
    // ResultContainer.recipeUsed of combiner/stonecutter menus
    pub result_recipe: Option<String>,
    // CrafterMenu: disabled slots
    pub crafter_disabled: [bool; 9],
    // BeaconMenu: client-side only state is in the block entity
}

pub struct Menu {
    pub container_id: i32,
    pub kind: MenuKind,
    pub slots: Vec<Slot>,
    state_id: Cell<i32>,
    pub carried: ItemStack,
    quickcraft_status: i32,
    quickcraft_type: i32,
    quickcraft_slots: Vec<usize>,
    remote_slots: RefCell<Vec<Remote>>,
    remote_carried: RefCell<Remote>,
    remote_data: RefCell<Vec<i32>>,
    /// vanilla `lastSlots` (slot listeners: the `inventory_changed` trigger)
    last_slots: RefCell<Vec<ItemStack>>,
    suppress_remote_updates: Cell<bool>,
    /// menu-owned containers ([`Source::Local`])
    pub local: RefCell<Vec<ItemStack>>,
    /// vanilla `ResultContainer.recipeUsed` (crafting)
    pub recipe_used: RefCell<Option<String>>,
    /// vanilla `ResultSlot.removeCount` / `FurnaceResultSlot.removeCount` / merchant result
    pub result_remove_count: Cell<i32>,
    /// state of the vanilla subclass
    pub state: RefCell<MenuState>,
    /// the player this menu was opened for (synchronizer target)
    pub owner: Cell<usize>,
}

/// Item registries for network conversion.
fn reg<'a>(ctx: &'a Ctx) -> &'a crate::data::GameData {
    &ctx.shared.data
}

/// vanilla `addStandardInventorySlots`: 27 main slots, then the hotbar.
pub fn standard_inventory_slots(slots: &mut Vec<Slot>) {
    for i in 9..36 {
        slots.push(Slot { source: Source::Player(i), kind: SlotKind::Normal });
    }
    for i in 0..9 {
        slots.push(Slot { source: Source::Player(crate::game::player::HOTBAR_START + i), kind: SlotKind::Normal });
    }
}

impl Menu {
    pub fn new(container_id: i32, kind: MenuKind, slots: Vec<Slot>) -> Menu {
        let n = slots.len();
        let locals = slots.iter().filter_map(|s| if let Source::Local(i) = s.source { Some(i + 1) } else { None }).max().unwrap_or(0);
        Menu {
            container_id,
            kind,
            slots,
            state_id: Cell::new(0),
            carried: ItemStack::EMPTY,
            quickcraft_status: 0,
            quickcraft_type: -1,
            quickcraft_slots: Vec::new(),
            remote_slots: RefCell::new(vec![Remote::Unknown; n]),
            remote_carried: RefCell::new(Remote::Unknown),
            remote_data: RefCell::new(vec![0; kind.data_count()]),
            last_slots: RefCell::new(vec![ItemStack::EMPTY; n]),
            suppress_remote_updates: Cell::new(false),
            local: RefCell::new(vec![ItemStack::EMPTY; locals]),
            recipe_used: RefCell::new(None),
            result_remove_count: Cell::new(0),
            state: RefCell::new(MenuState { selected: -1, enchant_clue: [-1; 3], level_clue: [-1; 3], ..Default::default() }),
            owner: Cell::new(usize::MAX),
        }
    }

    /// vanilla InventoryMenu (46 slots over the player's storage).
    pub fn inventory() -> Menu {
        let mut slots = Vec::with_capacity(46);
        slots.push(Slot { source: Source::Player(0), kind: SlotKind::CraftResult });
        for i in 1..5 {
            slots.push(Slot { source: Source::Player(i), kind: SlotKind::Normal });
        }
        for (i, a) in [ArmorPiece::Head, ArmorPiece::Chest, ArmorPiece::Legs, ArmorPiece::Feet].into_iter().enumerate() {
            slots.push(Slot { source: Source::Player(5 + i), kind: SlotKind::Armor(a) });
        }
        for i in 9..45 {
            slots.push(Slot { source: Source::Player(i), kind: SlotKind::Normal });
        }
        slots.push(Slot { source: Source::Player(OFFHAND_SLOT), kind: SlotKind::Offhand });
        Menu::new(0, MenuKind::Inventory, slots)
    }

    pub fn state_id(&self) -> i32 {
        self.state_id.get()
    }
    /// vanilla incrementStateId (15 bits)
    pub fn increment_state_id(&self) -> i32 {
        self.state_id.set((self.state_id.get() + 1) & 32767);
        self.state_id.get()
    }
    /// vanilla isValidSlotIndex
    pub fn is_valid_slot_index(&self, i: i32) -> bool {
        i == -1 || i == -999 || i < self.slots.len() as i32
    }
    /// Whether this menu shows the block entity at `pos` (chest opener counting).
    pub fn uses_block_entity(&self, pos: BlockPos) -> bool {
        match self.kind {
            MenuKind::Chest { first, second, .. } => first == pos || second == Some(pos),
            _ => self.slots.iter().any(|s| matches!(s.source, Source::BlockEntity(p, _) if p == pos)),
        }
    }
    /// The block this menu is bound to (vanilla `ContainerLevelAccess` position).
    pub fn block_pos(&self) -> Option<BlockPos> {
        match self.kind {
            MenuKind::Inventory => None,
            MenuKind::Chest { first, .. } => Some(first),
            MenuKind::Crafting { pos }
            | MenuKind::Container { pos, .. }
            | MenuKind::Furnace { pos, .. }
            | MenuKind::Brewing { pos }
            | MenuKind::Beacon { pos }
            | MenuKind::Anvil { pos }
            | MenuKind::Smithing { pos }
            | MenuKind::Enchanting { pos }
            | MenuKind::Grindstone { pos }
            | MenuKind::Stonecutter { pos }
            | MenuKind::Loom { pos }
            | MenuKind::Cartography { pos }
            | MenuKind::Crafter { pos }
            | MenuKind::Lectern { pos } => Some(pos),
            MenuKind::Merchant { .. } => None,
        }
    }

    // ---- slot access ------------------------------------------------------------------------

    pub fn get(&self, ctx: &Ctx, player: usize, i: usize) -> ItemStack {
        match self.slots[i].source {
            Source::Player(s) => ctx.players[player].inventory[s].clone(),
            Source::BlockEntity(pos, s) => ctx
                .level
                .block_entity(pos)
                .and_then(|be| be.logic.container_ref())
                .and_then(|c| c.get(s).cloned())
                .unwrap_or(ItemStack::EMPTY),
            Source::Local(s) => self.local.borrow().get(s).cloned().unwrap_or(ItemStack::EMPTY),
        }
    }
    /// A menu-local container item.
    pub fn local_item(&self, i: usize) -> ItemStack {
        self.local.borrow().get(i).cloned().unwrap_or(ItemStack::EMPTY)
    }
    /// Write a menu-local item without container notifications (vanilla `ResultContainer.setItem`
    /// or a direct `items.set`).
    pub fn set_local_raw(&self, i: usize, s: ItemStack) {
        if let Some(v) = self.local.borrow_mut().get_mut(i) {
            *v = s.normalized();
        }
    }
    /// vanilla Slot.set (container.setItem + setChanged)
    pub fn set(&self, ctx: &mut Ctx, player: usize, i: usize, stack: ItemStack) {
        let stack = stack.normalized();
        match self.slots[i].source {
            Source::Local(s) => {
                let mut stack = stack;
                // vanilla SimpleContainer.setItem → limitSize(getMaxStackSize(stack)) (99)
                stack.limit_size(stack.max_stack_size().min(99));
                self.set_local_raw(s, stack);
                self.slots_changed(ctx, player, i);
            }
            Source::Player(s) => {
                ctx.players[player].inventory[s] = stack;
                if self.is_crafting_grid_slot(i) {
                    crafting::slot_changed_crafting_grid(self, ctx, player);
                }
            }
            Source::BlockEntity(pos, s) => container::set_block_entity_item(ctx, pos, s, stack),
        }
    }
    /// vanilla `slotsChanged(container)` of the menus that react to their own containers.
    fn slots_changed(&self, ctx: &mut Ctx, player: usize, slot: usize) {
        match self.kind {
            MenuKind::Inventory | MenuKind::Crafting { .. } => {
                if self.is_crafting_grid_slot(slot) {
                    crafting::slot_changed_crafting_grid(self, ctx, player);
                }
            }
            MenuKind::Anvil { .. } if slot < 2 => combiner::anvil_create_result(self, ctx, player),
            MenuKind::Smithing { .. } if slot < 3 => combiner::smithing_slots_changed(self, ctx, player),
            MenuKind::Enchanting { .. } if slot < 2 => enchanting::slots_changed(self, ctx, player),
            MenuKind::Grindstone { .. } if slot < 2 => station::grindstone_create_result(self, ctx, player),
            MenuKind::Stonecutter { .. } if slot == 0 => station::stonecutter_slots_changed(self, ctx, player),
            MenuKind::Loom { .. } if slot < 3 => station::loom_slots_changed(self, ctx, player),
            MenuKind::Cartography { .. } => station::cartography_slots_changed(self, ctx, player),
            // MerchantContainer.setItem (payment slots) / setChanged → updateSellItem
            MenuKind::Merchant { .. } if slot < 3 => merchant::update_sell_item(self, ctx, player),
            _ => {}
        }
    }
    /// vanilla Slot.getMaxStackSize() (container max 99; armor 1)
    pub fn slot_max(&self, i: usize) -> i32 {
        match self.slots[i].kind {
            SlotKind::Armor(_) | SlotKind::Filter(Filter::EnchantItem) | SlotKind::Filter(Filter::BeaconPayment) => 1,
            // vanilla BrewingStandMenu.PotionSlot.getMaxStackSize
            SlotKind::Filter(Filter::BrewingPotion) => 1,
            // vanilla Container.getMaxStackSize() = 99 for every vanilla container
            _ => 99,
        }
    }
    /// vanilla Slot.getMaxStackSize(stack)
    pub fn slot_max_for(&self, i: usize, s: &ItemStack) -> i32 {
        if self.slots[i].kind == SlotKind::FurnaceFuel && s.is("minecraft:bucket") {
            return 1;
        }
        self.slot_max(i).min(s.max_stack_size())
    }
    /// vanilla Slot.mayPlace
    pub fn may_place(&self, i: usize, s: &ItemStack) -> bool {
        match self.slots[i].kind {
            SlotKind::CraftResult | SlotKind::Result | SlotKind::FurnaceResult | SlotKind::Display => false,
            SlotKind::Armor(a) => equippable_slot(s).as_deref() == Some(a.name()),
            SlotKind::FurnaceFuel => s.has_component("minecraft:cooking_fuel") || s.is("minecraft:bucket"),
            SlotKind::Filter(f) => self.filter_allows(f, i, s),
            _ => true,
        }
    }
    fn filter_allows(&self, f: Filter, i: usize, s: &ItemStack) -> bool {
        let res = crate::item::resources::get();
        match f {
            Filter::EnchantItem => true,
            Filter::Lapis => s.is("minecraft:lapis_lazuli"),
            Filter::Grindstone => s.is_damageable_item() || crate::enchant::has_any_enchantments(s),
            Filter::CartographyMap => s.has_component("minecraft:map_id"),
            Filter::CartographyAdditional => s.is("minecraft:paper") || s.is("minecraft:map") || s.is("minecraft:glass_pane"),
            Filter::LoomBanner => crate::block::registry::item_is_instance(s.item, "BannerItem"),
            Filter::LoomDye => s.has_component("minecraft:dye"),
            Filter::LoomPattern => s.has_component("minecraft:provides_banner_patterns"),
            Filter::SmithingTemplate => res.recipes.property_set_contains("minecraft:smithing_template", s),
            Filter::SmithingBase => res.recipes.property_set_contains("minecraft:smithing_base", s),
            Filter::SmithingAddition => res.recipes.property_set_contains("minecraft:smithing_addition", s),
            Filter::BrewingPotion => brewing::may_place_potion(s),
            Filter::BrewingIngredient => brewing::is_ingredient(s),
            Filter::BrewingFuel => brewing::is_fuel(s),
            Filter::BeaconPayment => res.item_in_tag("minecraft:beacon_payment_items", s.item),
            Filter::ShulkerBox => container::can_go_in_shulker_box(s),
            Filter::Crafter => self.crafter_slot_enabled(i),
        }
    }
    /// vanilla CrafterMenu.isSlotDisabled (the block entity's slot states, mirrored on open and
    /// on every slot state change)
    fn crafter_slot_enabled(&self, i: usize) -> bool {
        !self.state.borrow().crafter_disabled.get(i).copied().unwrap_or(false)
    }
    /// vanilla Slot.mayPickup
    pub fn may_pickup(&self, ctx: &Ctx, player: usize, i: usize) -> bool {
        match self.slots[i].kind {
            SlotKind::Armor(_) => {
                let it = self.get(ctx, player, i);
                // vanilla: PREVENT_ARMOR_CHANGE effect (curse of binding) unless creative
                !(!it.is_empty() && !ctx.players[player].is_creative() && has_binding_curse(&it))
            }
            SlotKind::Display => false,
            SlotKind::Result => match self.kind {
                MenuKind::Anvil { .. } => combiner::anvil_may_pickup(self, ctx, player),
                MenuKind::Merchant { .. } => merchant::may_pickup(self, ctx),
                _ => true,
            },
            _ => true,
        }
    }
    /// Whether removing from slot `i` takes the whole stack (vanilla `ResultContainer.removeItem`).
    pub fn is_result_container(&self, i: usize) -> bool {
        matches!(self.slots[i].kind, SlotKind::CraftResult | SlotKind::Result)
    }

    // ---- data slots ---------------------------------------------------------------------------

    /// Current values of the menu's data slots (vanilla `DataSlot.get` in order).
    pub fn data_values(&self, ctx: &Ctx, player: usize) -> Vec<i32> {
        let st = self.state.borrow();
        match self.kind {
            MenuKind::Furnace { pos, .. } => furnace::data(ctx, pos).to_vec(),
            MenuKind::Brewing { pos } => brewing::data(ctx, pos).to_vec(),
            MenuKind::Beacon { pos } => beacon::data(ctx, pos).to_vec(),
            MenuKind::Anvil { .. } => vec![st.cost],
            MenuKind::Smithing { .. } => vec![st.has_recipe_error],
            MenuKind::Stonecutter { .. } | MenuKind::Loom { .. } => vec![st.selected],
            MenuKind::Lectern { pos } => vec![lectern::page(ctx, pos)],
            MenuKind::Crafter { pos } => crafter::data(ctx, pos).to_vec(),
            MenuKind::Enchanting { .. } => {
                let mut v = Vec::with_capacity(10);
                v.extend_from_slice(&st.costs);
                v.push(st.enchantment_seed);
                v.extend_from_slice(&st.enchant_clue);
                v.extend_from_slice(&st.level_clue);
                let _ = (ctx, player);
                v
            }
            _ => Vec::new(),
        }
    }

    // ---- synchronisation (vanilla broadcastChanges / sendAllDataToRemote) ---------------------

    fn remote_matches(&self, i: Option<usize>, local: &ItemStack) -> bool {
        let mut slots = self.remote_slots.borrow_mut();
        let mut carried = self.remote_carried.borrow_mut();
        let r = match i {
            Some(i) => &mut slots[i],
            None => &mut *carried,
        };
        match r {
            Remote::Unknown => false,
            Remote::Stack(s) => s == local,
            Remote::Hashed(h) => {
                if hashed_matches(h.as_ref(), local) {
                    *r = Remote::Stack(local.clone());
                    true
                } else {
                    false
                }
            }
        }
    }

    /// vanilla sendAllDataToRemote → ClientboundContainerSetContentPacket + data values
    pub fn send_all_data_to_remote(&mut self, ctx: &Ctx, player: usize) {
        self.send_all_ref(ctx, player);
    }
    fn send_all_ref(&self, ctx: &Ctx, player: usize) {
        let items: Vec<ItemStack> = (0..self.slots.len()).map(|i| self.get(ctx, player, i)).collect();
        self.send_all_items(items, &ctx.players[player], reg(ctx));
        let data = self.data_values(ctx, player);
        *self.remote_data.borrow_mut() = data.clone();
        for (id, v) in data.into_iter().enumerate() {
            ctx.players[player].send(&play::ContainerSetData { container_id: self.container_id, id: id as i16, value: v as i16 });
        }
    }

    /// [`Menu::send_all_data_to_remote`] for menus whose slots are all the player's own
    /// (the inventory menu), usable without a `Ctx`.
    pub fn send_all_for_player(&mut self, p: &Player, reg: &crate::data::GameData) {
        let items: Vec<ItemStack> = (0..self.slots.len()).map(|i| player_slot(self, p, i)).collect();
        self.send_all_items(items, p, reg);
    }

    fn send_all_items(&self, items: Vec<ItemStack>, p: &Player, r: &crate::data::GameData) {
        for (i, it) in items.iter().enumerate() {
            self.remote_slots.borrow_mut()[i] = Remote::Stack(it.clone());
        }
        *self.remote_carried.borrow_mut() = Remote::Stack(self.carried.clone());
        let state_id = self.increment_state_id();
        p.send(&play::ContainerSetContent {
            container_id: self.container_id,
            state_id,
            items: items.iter().map(|s| s.to_network(r)).collect(),
            carried: self.carried.to_network(r),
        });
    }

    /// vanilla broadcastChanges (slots, then carried, then data slots)
    pub fn broadcast_changes(&mut self, ctx: &Ctx, player: usize) {
        self.broadcast_ref(ctx, player);
    }
    /// [`Menu::broadcast_changes`] through a shared reference (vanilla menus call
    /// `broadcastChanges()` from inside `createResult`, `slotsChanged`, ...).
    pub fn broadcast_ref(&self, ctx: &Ctx, player: usize) {
        let items: Vec<ItemStack> = (0..self.slots.len()).map(|i| self.get(ctx, player, i)).collect();
        self.broadcast_items(items, &ctx.players[player], reg(ctx));
        if self.suppress_remote_updates.get() {
            return;
        }
        let data = self.data_values(ctx, player);
        let mut remote = self.remote_data.borrow_mut();
        for (id, v) in data.into_iter().enumerate() {
            if remote.get(id).copied() != Some(v) {
                if let Some(r) = remote.get_mut(id) {
                    *r = v;
                }
                ctx.players[player].send(&play::ContainerSetData { container_id: self.container_id, id: id as i16, value: v as i16 });
            }
        }
    }

    /// [`Menu::broadcast_changes`] for player-only menus, usable without a `Ctx`.
    pub fn broadcast_changes_for_player(&mut self, p: &Player, reg: &crate::data::GameData) {
        let items: Vec<ItemStack> = (0..self.slots.len()).map(|i| player_slot(self, p, i)).collect();
        self.broadcast_items(items, p, reg);
    }

    fn broadcast_items(&self, items: Vec<ItemStack>, p: &Player, r: &crate::data::GameData) {
        // vanilla triggerSlotListeners (runs even while remote updates are suppressed):
        // ServerPlayer.containerListener → INVENTORY_CHANGED for the player's Inventory slots
        {
            let mut last = self.last_slots.borrow_mut();
            for (i, cur) in items.iter().enumerate() {
                if last.get(i).is_some_and(|l| l != cur) {
                    last[i] = cur.clone();
                    if matches!(self.slots[i].source, Source::Player(s) if s >= 5) {
                        crate::advancement::progress::queue_inventory_change(&p.profile.id, cur.clone());
                    }
                }
            }
        }
        if self.suppress_remote_updates.get() {
            return;
        }
        for (i, cur) in items.into_iter().enumerate() {
            if !self.remote_matches(Some(i), &cur) {
                let state_id = self.increment_state_id();
                p.send(&play::ContainerSetSlot { container_id: self.container_id, state_id, slot: i as i16, item: cur.to_network(r) });
                self.remote_slots.borrow_mut()[i] = Remote::Stack(cur);
            }
        }
        let carried = self.carried.clone();
        if !self.remote_matches(None, &carried) {
            p.send(&play::SetCursorItem { item: carried.to_network(r) });
            *self.remote_carried.borrow_mut() = Remote::Stack(carried);
        }
    }

    /// vanilla broadcastFullState
    pub fn broadcast_full_state(&mut self, ctx: &Ctx, player: usize) {
        self.send_all_data_to_remote(ctx, player);
    }

    /// vanilla setRemoteSlot (the client is known to hold `s`, e.g. after an explicit packet)
    pub fn set_remote_slot(&self, i: usize, s: ItemStack) {
        if let Some(r) = self.remote_slots.borrow_mut().get_mut(i) {
            *r = Remote::Stack(s);
        }
    }

    /// vanilla handleContainerClick (after the container id / spectator / validity checks).
    pub fn handle_click(&mut self, ctx: &mut Ctx, player: usize, c: &play::ContainerClick) {
        let full_resync = c.state_id != self.state_id.get();
        self.suppress_remote_updates.set(true);
        if let Err(e) = click::clicked(self, ctx, player, c.slot as i32, c.button as i32, c.input) {
            // vanilla: the exception escapes the handler and is logged + suppressed; the rest of
            // the handler (remote slot bookkeeping, resume, broadcast) does not run.
            tracing::error!("Failed to handle packet ServerboundContainerClickPacket, suppressing error: {}", e.0);
            return;
        }
        for (slot, h) in &c.changed {
            let s = *slot as i32;
            let mut rs = self.remote_slots.borrow_mut();
            if s >= 0 && (s as usize) < rs.len() {
                rs[s as usize] = Remote::Hashed(h.clone());
            } else {
                tracing::debug!("Incorrect slot index: {s} available slots: {}", rs.len());
            }
        }
        *self.remote_carried.borrow_mut() = Remote::Hashed(c.carried.clone());
        self.suppress_remote_updates.set(false);
        if full_resync {
            self.broadcast_full_state(ctx, player);
        } else {
            self.broadcast_changes(ctx, player);
        }
    }

    /// vanilla `clearContainer(player, container)` for the menu-local slots `range`.
    fn clear_local(&self, ctx: &mut Ctx, player: usize, range: std::ops::Range<usize>) {
        for i in range {
            let s = std::mem::replace(&mut self.local.borrow_mut()[i], ItemStack::EMPTY);
            if !s.is_empty() {
                drop_or_place_in_inventory(ctx, player, s);
            }
        }
    }

    /// vanilla AbstractContainerMenu.removed (+ the subclasses' overrides)
    pub fn removed(&mut self, ctx: &mut Ctx, player: usize) {
        let carried = std::mem::replace(&mut self.carried, ItemStack::EMPTY);
        if !carried.is_empty() {
            drop_or_place_in_inventory(ctx, player, carried);
        }
        match self.kind {
            MenuKind::Inventory => {
                for i in 1..5 {
                    let s = std::mem::replace(&mut ctx.players[player].inventory[i], ItemStack::EMPTY);
                    if !s.is_empty() {
                        drop_or_place_in_inventory(ctx, player, s);
                    }
                }
            }
            // vanilla CraftingMenu.removed → clearContainer(player, craftSlots)
            MenuKind::Crafting { .. } => self.clear_local(ctx, player, 1..10),
            MenuKind::Chest { first, second, .. } => {
                // vanilla ChestMenu.removed → container.stopOpen (CompoundContainer: both halves)
                crate::block_entity::chest::stop_open(ctx, first, player);
                if let Some(s) = second {
                    crate::block_entity::chest::stop_open(ctx, s, player);
                }
            }
            MenuKind::Container { pos, ty } => container::stop_open(ctx, pos, ty, player),
            // ItemCombinerMenu.removed → clearContainer(inputSlots)
            MenuKind::Anvil { .. } => self.clear_local(ctx, player, 0..2),
            MenuKind::Smithing { .. } => self.clear_local(ctx, player, 0..3),
            MenuKind::Enchanting { .. } | MenuKind::Grindstone { .. } => self.clear_local(ctx, player, 0..2),
            MenuKind::Stonecutter { .. } => {
                // vanilla: resultContainer.removeItemNoUpdate(1); clearContainer(container)
                self.set_local_raw(1, ItemStack::EMPTY);
                self.clear_local(ctx, player, 0..1);
            }
            MenuKind::Cartography { .. } => {
                self.set_local_raw(2, ItemStack::EMPTY);
                self.clear_local(ctx, player, 0..2);
            }
            MenuKind::Loom { .. } => self.clear_local(ctx, player, 0..3),
            // vanilla BeaconMenu.removed: the payment item is dropped
            MenuKind::Beacon { .. } => beacon::removed(self, ctx, player),
            MenuKind::Furnace { .. } | MenuKind::Brewing { .. } | MenuKind::Crafter { .. } | MenuKind::Lectern { .. } => {}
            // MerchantMenu.removed: trading player cleared, payment items back to the inventory
            MenuKind::Merchant { .. } => {
                merchant::removed(self, ctx, player);
                self.clear_local(ctx, player, 0..2);
            }
        }
    }

    /// vanilla transferState(other): slots showing the same container slot take over the
    /// other menu's remote (client-known) state.
    pub fn transfer_state(&mut self, other: &Menu) {
        let theirs = other.remote_slots.borrow();
        let mut mine = self.remote_slots.borrow_mut();
        for (i, slot) in self.slots.iter().enumerate() {
            if matches!(slot.source, Source::Local(_)) {
                continue;
            }
            if let Some(j) = other.slots.iter().position(|o| o.source == slot.source) {
                mine[i] = theirs[j].clone();
            }
        }
    }

    /// vanilla stillValid
    pub fn still_valid(&self, ctx: &Ctx, player: usize) -> bool {
        let near = |pos: BlockPos| ctx.players[player].within_block_range(pos.x, pos.y, pos.z, 4.0);
        // vanilla AbstractContainerMenu.stillValid(access, player, block)
        let block_is = |pos: BlockPos, name: &str| ctx.block_state(pos).block().name() == name && near(pos);
        match self.kind {
            MenuKind::Inventory => true,
            MenuKind::Crafting { pos } => block_is(pos, "minecraft:crafting_table"),
            MenuKind::Chest { first, second, .. } => {
                // vanilla ChestBlockEntity.stillValid: block entity present + within 4 blocks of reach
                [Some(first), second].into_iter().flatten().all(|p| ctx.level.block_entity(p).is_some() && near(p))
            }
            // vanilla Container.stillValidBlockEntity (block entity still there + in range)
            MenuKind::Container { pos, .. }
            | MenuKind::Furnace { pos, .. }
            | MenuKind::Brewing { pos }
            | MenuKind::Crafter { pos }
            | MenuKind::Lectern { pos } => ctx.level.block_entity(pos).is_some() && near(pos),
            MenuKind::Beacon { pos } => block_is(pos, "minecraft:beacon"),
            MenuKind::Anvil { pos } => ctx.block_in_tag("minecraft:anvil", ctx.block_state(pos).block()) && near(pos),
            MenuKind::Smithing { pos } => block_is(pos, "minecraft:smithing_table"),
            MenuKind::Enchanting { pos } => block_is(pos, "minecraft:enchanting_table"),
            MenuKind::Grindstone { pos } => block_is(pos, "minecraft:grindstone"),
            MenuKind::Stonecutter { pos } => block_is(pos, "minecraft:stonecutter"),
            MenuKind::Loom { pos } => block_is(pos, "minecraft:loom"),
            MenuKind::Cartography { pos } => block_is(pos, "minecraft:cartography_table"),
            MenuKind::Merchant { .. } => merchant::still_valid(self, ctx, player),
        }
    }

    /// vanilla clickMenuButton (enchanting, stonecutter, loom, lectern)
    pub fn click_menu_button(&mut self, ctx: &mut Ctx, player: usize, button: i32) -> bool {
        match self.kind {
            MenuKind::Enchanting { .. } => enchanting::click_menu_button(self, ctx, player, button),
            MenuKind::Stonecutter { .. } => station::stonecutter_click_button(self, ctx, player, button),
            MenuKind::Loom { .. } => station::loom_click_button(self, ctx, player, button),
            MenuKind::Lectern { pos } => lectern::click_menu_button(self, ctx, player, pos, button),
            _ => false,
        }
    }
}

/// A player-sourced slot read without a `Ctx` (block-entity slots read as empty).
fn player_slot(m: &Menu, p: &Player, i: usize) -> ItemStack {
    match m.slots[i].source {
        Source::Player(s) => p.inventory.get(s).cloned().unwrap_or(ItemStack::EMPTY),
        Source::BlockEntity(..) => ItemStack::EMPTY,
        Source::Local(s) => m.local.borrow().get(s).cloned().unwrap_or(ItemStack::EMPTY),
    }
}

/// vanilla AbstractContainerMenu.dropOrPlaceInInventory
pub fn drop_or_place_in_inventory(ctx: &mut Ctx, player: usize, stack: ItemStack) {
    if ctx.players[player].removed || ctx.players[player].out.is_closed() {
        crate::entity::types::item::drop_from_player(ctx, player, stack, false, false);
        return;
    }
    let (rest, changed) = inventory::place_item_back(&mut ctx.players[player], stack);
    for slot in changed {
        let st = inventory::inv_to_storage(slot).unwrap_or(0);
        let item = ctx.players[player].inventory[st].to_network(&*ctx.shared.data);
        ctx.players[player].send(&play::SetPlayerInventory { slot: slot as i32, item });
    }
    if !rest.is_empty() {
        crate::entity::types::item::drop_from_player(ctx, player, rest, false, false);
    }
}

/// vanilla `AbstractContainerMenu.getRedstoneSignalFromContainer` over a container's items
/// (`max_stack` = the container's `getMaxStackSize()`, 99 for vanilla containers; per item the
/// smaller of it and the stack's max). For comparators (agent B).
pub fn redstone_signal_from_container(items: &[ItemStack], max_stack: i32) -> i32 {
    if items.is_empty() {
        return 0;
    }
    let mut total = 0.0f32;
    for s in items {
        if !s.is_empty() {
            total += s.count as f32 / max_stack.min(s.max_stack_size()) as f32;
        }
    }
    let alpha = total / items.len() as f32;
    // vanilla Mth.lerpDiscrete(alpha, 0, 15) = floor(alpha * 14) + (alpha > 0 ? 1 : 0)
    crate::physics::floor((alpha * 14.0) as f64) + if alpha > 0.0 { 1 } else { 0 }
}

/// vanilla `getRedstoneSignalFromBlockEntity` for the block entity at `pos` (0 if not a container).
pub fn redstone_signal_from_block_entity(ctx: &Ctx, pos: BlockPos) -> i32 {
    match ctx.level.block_entity(pos).and_then(|be| be.logic.container_ref()) {
        Some(items) => redstone_signal_from_container(items, 99),
        None => 0,
    }
}

/// vanilla HashedStack.matches(stack, hasher)
fn hashed_matches(h: Option<&HashedStack>, s: &ItemStack) -> bool {
    let Some(h) = h else { return s.is_empty() };
    if s.is_empty() || h.count != s.count || h.item != s.item {
        return false;
    }
    if h.removed.len() != s.removed.len() || !s.removed.iter().all(|r| h.removed.contains(r)) {
        return false;
    }
    if h.added.len() != s.added.len() {
        return false;
    }
    s.added.iter().all(|c| {
        let Some((_, expected)) = h.added.iter().find(|(t, _)| *t == c.type_id) else { return false };
        // unhashable component → treated as a mismatch (the slot is resent, never corrupted)
        hash::component_hash(c.type_id, &c.value) == Some(*expected)
    })
}

/// Equipment slot of an item (`equippable` component; defaults from the jar's item data).
pub fn equippable_slot(s: &ItemStack) -> Option<String> {
    if s.is_empty() {
        return None;
    }
    if let Some(mc_nbt::Tag::Compound(c)) = s.get("minecraft:equippable") {
        return c.get("slot").and_then(|v| v.as_str()).map(str::to_owned);
    }
    if s.is_removed("minecraft:equippable") {
        return None;
    }
    crate::item::default_components(s.item)?.get("minecraft:equippable")?.get("slot")?.as_str().map(str::to_owned)
}

/// vanilla EnchantmentHelper.has(stack, PREVENT_ARMOR_CHANGE): only curse of binding has that
/// effect in the vanilla data pack.
fn has_binding_curse(s: &ItemStack) -> bool {
    s.get("minecraft:enchantments").and_then(|t| t.as_compound()).is_some_and(|c| c.contains_key("minecraft:binding_curse"))
}

impl Player {
    /// Take the active menu (open container, else the inventory menu) out of the player.
    pub fn take_menu(&mut self) -> Menu {
        match self.container_menu.take() {
            Some(m) => m,
            None => std::mem::replace(&mut self.inventory_menu, Menu::new(0, MenuKind::Inventory, Vec::new())),
        }
    }
    /// Put back a menu taken with [`Player::take_menu`].
    pub fn put_menu(&mut self, m: Menu) {
        if m.kind == MenuKind::Inventory {
            self.inventory_menu = m;
        } else {
            self.container_menu = Some(m);
        }
    }
}

#[cfg(test)]
mod diff_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn container_signal() {
        let stone = ItemStack::of("minecraft:stone", 64).unwrap();
        let pearl = ItemStack::of("minecraft:ender_pearl", 16).unwrap();
        // one full stack in 27 slots: lerpDiscrete(1/27) = 1
        let mut items = vec![ItemStack::EMPTY; 27];
        items[0] = stone.clone();
        assert_eq!(redstone_signal_from_container(&items, 99), 1);
        assert_eq!(redstone_signal_from_container(&vec![stone; 27], 99), 15);
        // max stack 16 counts as full
        let mut h = vec![ItemStack::EMPTY; 5];
        h[0] = pearl;
        assert_eq!(redstone_signal_from_container(&h, 99), 3);
        assert_eq!(redstone_signal_from_container(&[ItemStack::EMPTY; 9], 99), 0);
    }
}
