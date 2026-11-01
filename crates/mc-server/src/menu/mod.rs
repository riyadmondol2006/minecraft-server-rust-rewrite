//! Container menus (vanilla `AbstractContainerMenu`, `Slot`, `RemoteSlot`,
//! `ContainerSynchronizer` of `ServerPlayer`).
//!
//! OWNERSHIP: agent C (inventories / crafting / recipes / loot).
//!
//! A [`Menu`] is a list of [`Slot`]s, each pointing into a container: the player's own storage
//! (`Player.inventory`, see [`inventory`]) or a block entity's item list. Clicks run the literal
//! port of `AbstractContainerMenu.doClick` ([`click`]); synchronisation keeps vanilla's remote
//! slot state (exact stacks after a send, the client's `HashedStack` after a click) and the
//! state id, so the packets equal vanilla's for the same inputs.
//!
//! Lifetime: `Player.inventory_menu` always exists (container id 0); an open container lives in
//! `Player.container_menu`. Code that runs a click takes the menu out of the player
//! ([`Player::take_menu`]) and puts it back afterwards.

pub mod chest;
pub mod click;
pub mod crafting;
pub mod inventory;

use std::cell::{Cell, RefCell};

use mc_protocol::packets::play::{self, HashedStack};
use mc_protocol::types::BlockPos;

use crate::game::ctx::Ctx;
use crate::game::player::{OFFHAND_SLOT, Player};
use crate::item::{ItemStack, hash};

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

/// Slot behaviour (vanilla `Slot` subclasses).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotKind {
    Normal,
    /// vanilla ArmorSlot (max stack 1, equippable check, binding curse)
    Armor(ArmorPiece),
    /// vanilla InventoryMenu offhand slot
    Offhand,
    /// vanilla ResultSlot (crafting output; crafting is agent C's — never accepts items)
    CraftResult,
}

#[derive(Clone, Copy, Debug)]
pub struct Slot {
    pub source: Source,
    pub kind: SlotKind,
}

/// vanilla RemoteSlot.Synchronized
#[derive(Clone, Debug)]
enum Remote {
    Unknown,
    Stack(ItemStack),
    Hashed(Option<HashedStack>),
}

/// What kind of menu (and how to open it on the client).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKind {
    Inventory,
    /// vanilla ChestMenu (`rows` × 9 container slots from one or two chests)
    Chest { rows: u8, first: BlockPos, second: Option<BlockPos> },
    /// vanilla CraftingMenu (crafting table at `pos`; grid and result are menu-local)
    Crafting { pos: BlockPos },
}

impl MenuKind {
    /// `minecraft:menu` registry name
    pub fn menu_type(self) -> Option<&'static str> {
        match self {
            MenuKind::Inventory => None,
            MenuKind::Crafting { .. } => Some("minecraft:crafting"),
            MenuKind::Chest { rows, .. } => Some(match rows {
                1 => "minecraft:generic_9x1",
                2 => "minecraft:generic_9x2",
                3 => "minecraft:generic_9x3",
                4 => "minecraft:generic_9x4",
                5 => "minecraft:generic_9x5",
                _ => "minecraft:generic_9x6",
            }),
        }
    }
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
    remote_carried: Remote,
    suppress_remote_updates: bool,
    /// menu-owned containers ([`Source::Local`])
    pub local: RefCell<Vec<ItemStack>>,
    /// vanilla `ResultContainer.recipeUsed` (crafting)
    pub recipe_used: RefCell<Option<String>>,
    /// vanilla `ResultSlot.removeCount`
    pub result_remove_count: Cell<i32>,
}

/// Item registries for network conversion.
fn reg<'a>(ctx: &'a Ctx) -> &'a crate::data::GameData {
    &ctx.shared.data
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
            remote_carried: Remote::Unknown,
            suppress_remote_updates: false,
            local: RefCell::new(vec![ItemStack::EMPTY; locals]),
            recipe_used: RefCell::new(None),
            result_remove_count: Cell::new(0),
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
            MenuKind::Inventory | MenuKind::Crafting { .. } => false,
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
    /// vanilla Slot.set (container.setItem + setChanged)
    pub fn set(&self, ctx: &mut Ctx, player: usize, i: usize, stack: ItemStack) {
        let stack = stack.normalized();
        match self.slots[i].source {
            Source::Local(s) => {
                if let Some(v) = self.local.borrow_mut().get_mut(s) {
                    *v = stack;
                }
            }
            Source::Player(s) => ctx.players[player].inventory[s] = stack,
            Source::BlockEntity(pos, s) => {
                if let Some(c) = ctx.level.block_entity_mut(pos).and_then(|be| be.logic.container())
                    && s < c.len()
                {
                    c[s] = stack;
                }
                // vanilla setChanged → chunk unsaved + comparator update
                ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
                let state = ctx.block_state(pos);
                if !state.is_air() {
                    ctx.update_neighbour_for_output_signal(pos, state.block());
                }
            }
        }
        // vanilla CraftingContainer.setItem → menu.slotsChanged
        if self.is_crafting_grid_slot(i) {
            crafting::slot_changed_crafting_grid(self, ctx, player);
        }
    }
    /// vanilla Slot.getMaxStackSize() (container max 99; armor 1)
    pub fn slot_max(&self, i: usize) -> i32 {
        match self.slots[i].kind {
            SlotKind::Armor(_) => 1,
            _ => 99,
        }
    }
    /// vanilla Slot.getMaxStackSize(stack)
    pub fn slot_max_for(&self, i: usize, s: &ItemStack) -> i32 {
        self.slot_max(i).min(s.max_stack_size())
    }
    /// vanilla Slot.mayPlace
    pub fn may_place(&self, i: usize, s: &ItemStack) -> bool {
        match self.slots[i].kind {
            SlotKind::CraftResult => false,
            SlotKind::Armor(a) => equippable_slot(s).as_deref() == Some(a.name()),
            _ => true,
        }
    }
    /// vanilla Slot.mayPickup
    pub fn may_pickup(&self, ctx: &Ctx, player: usize, i: usize) -> bool {
        match self.slots[i].kind {
            SlotKind::Armor(_) => {
                let it = self.get(ctx, player, i);
                // vanilla: PREVENT_ARMOR_CHANGE effect (curse of binding) unless creative
                !(!it.is_empty() && !ctx.players[player].is_creative() && has_binding_curse(&it))
            }
            _ => true,
        }
    }

    // ---- synchronisation (vanilla broadcastChanges / sendAllDataToRemote) ---------------------

    fn remote_matches(&mut self, i: Option<usize>, local: &ItemStack) -> bool {
        let mut slots = self.remote_slots.borrow_mut();
        let r = match i {
            Some(i) => &mut slots[i],
            None => &mut self.remote_carried,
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

    /// vanilla sendAllDataToRemote → ClientboundContainerSetContentPacket
    pub fn send_all_data_to_remote(&mut self, ctx: &Ctx, player: usize) {
        let items: Vec<ItemStack> = (0..self.slots.len()).map(|i| self.get(ctx, player, i)).collect();
        self.send_all_items(items, &ctx.players[player], reg(ctx));
    }

    /// [`Menu::send_all_data_to_remote`] for menus whose slots are all the player's own
    /// (the inventory menu), usable without a `Ctx`.
    pub fn send_all_for_player(&mut self, p: &Player, reg: &crate::data::GameData) {
        let items: Vec<ItemStack> = (0..self.slots.len()).map(|i| player_slot(self, p, i)).collect();
        self.send_all_items(items, p, reg);
    }

    fn send_all_items(&mut self, items: Vec<ItemStack>, p: &Player, r: &crate::data::GameData) {
        for (i, it) in items.iter().enumerate() {
            self.remote_slots.borrow_mut()[i] = Remote::Stack(it.clone());
        }
        self.remote_carried = Remote::Stack(self.carried.clone());
        let state_id = self.increment_state_id();
        p.send(&play::ContainerSetContent {
            container_id: self.container_id,
            state_id,
            items: items.iter().map(|s| s.to_network(r)).collect(),
            carried: self.carried.to_network(r),
        });
    }

    /// vanilla broadcastChanges (slots, then carried)
    pub fn broadcast_changes(&mut self, ctx: &Ctx, player: usize) {
        let items: Vec<ItemStack> = (0..self.slots.len()).map(|i| self.get(ctx, player, i)).collect();
        self.broadcast_items(items, &ctx.players[player], reg(ctx));
    }

    /// [`Menu::broadcast_changes`] for player-only menus, usable without a `Ctx`.
    pub fn broadcast_changes_for_player(&mut self, p: &Player, reg: &crate::data::GameData) {
        let items: Vec<ItemStack> = (0..self.slots.len()).map(|i| player_slot(self, p, i)).collect();
        self.broadcast_items(items, p, reg);
    }

    fn broadcast_items(&mut self, items: Vec<ItemStack>, p: &Player, r: &crate::data::GameData) {
        if self.suppress_remote_updates {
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
            self.remote_carried = Remote::Stack(carried);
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
        self.suppress_remote_updates = true;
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
        self.remote_carried = Remote::Hashed(c.carried.clone());
        self.suppress_remote_updates = false;
        if full_resync {
            self.broadcast_full_state(ctx, player);
        } else {
            self.broadcast_changes(ctx, player);
        }
    }

    /// vanilla AbstractContainerMenu.removed (+ InventoryMenu: craft grid back to inventory)
    pub fn removed(&mut self, ctx: &mut Ctx, player: usize) {
        let carried = std::mem::replace(&mut self.carried, ItemStack::EMPTY);
        if !carried.is_empty() {
            drop_or_place_in_inventory(ctx, player, carried);
        }
        if self.kind == MenuKind::Inventory {
            for i in 1..5 {
                let s = std::mem::replace(&mut ctx.players[player].inventory[i], ItemStack::EMPTY);
                if !s.is_empty() {
                    drop_or_place_in_inventory(ctx, player, s);
                }
            }
        }
        if let MenuKind::Crafting { .. } = self.kind {
            // vanilla CraftingMenu.removed → clearContainer(player, craftSlots)
            for i in 1..10 {
                let s = std::mem::replace(&mut self.local.borrow_mut()[i], ItemStack::EMPTY);
                if !s.is_empty() {
                    drop_or_place_in_inventory(ctx, player, s);
                }
            }
        }
        if let MenuKind::Chest { first, second, .. } = self.kind {
            // vanilla ChestMenu.removed → container.stopOpen (CompoundContainer: both halves)
            crate::block_entity::chest::stop_open(ctx, first, player);
            if let Some(s) = second {
                crate::block_entity::chest::stop_open(ctx, s, player);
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
        match self.kind {
            MenuKind::Inventory => true,
            MenuKind::Crafting { pos } => {
                // vanilla stillValid(access, player, Blocks.CRAFTING_TABLE)
                ctx.block_state(pos).block().name() == "minecraft:crafting_table" && ctx.players[player].within_block_range(pos.x, pos.y, pos.z, 4.0)
            }
            MenuKind::Chest { first, second, .. } => {
                // vanilla ChestBlockEntity.stillValid: block entity present + within 4 blocks of reach
                [Some(first), second].into_iter().flatten().all(|p| {
                    ctx.level.block_entity(p).is_some() && ctx.players[player].within_block_range(p.x, p.y, p.z, 4.0)
                })
            }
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
