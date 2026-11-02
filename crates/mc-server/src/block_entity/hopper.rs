//! Hoppers: vanilla `HopperBlockEntity` (`pushItemsTick`, `tryMoveItems`, `ejectItems`,
//! `suckInItems`, `addItem`, `tryMoveInItem`, transfer cooldowns incl. the hopper-to-hopper
//! skip tick) over a vanilla `Container` view of the level ([`Loc`]): block entities with items
//! (chests — double chests as `CompoundContainer` —, barrels, shulker boxes, hoppers,
//! dispensers, droppers, crafters), `WorldlyContainer` face rules (furnaces, brewing stands,
//! shulker boxes) and the composter's `WorldlyContainerHolder` containers.
//! Also used by droppers (`DropperBlock.dispenseFrom` → `addItem`).
//!
//! Not modelled: entity containers (chest / hopper minecarts and chest boats are not simulated).
//!
//! OWNERSHIP: gameplay (block entities).

use mc_data::BlockState;
use mc_nbt::{Compound, Tag};
use mc_protocol::types::{BlockPos, Direction};

use crate::block::PosExt;
use crate::block_entity::BlockEntityLogic;
use crate::game::ctx::Ctx;
use crate::item::ItemStack;

/// vanilla `HopperBlockEntity`
pub struct HopperBlockEntity {
    pub items: Vec<ItemStack>,
    /// vanilla `cooldownTime` (`TransferCooldown`, -1 when never set)
    pub cooldown: i32,
    /// vanilla `tickedGameTime`
    pub ticked_game_time: i64,
}

impl Default for HopperBlockEntity {
    fn default() -> Self {
        HopperBlockEntity { items: vec![ItemStack::EMPTY; 5], cooldown: -1, ticked_game_time: 0 }
    }
}

impl HopperBlockEntity {
    fn is_on_cooldown(&self) -> bool {
        self.cooldown > 0
    }
    fn is_on_custom_cooldown(&self) -> bool {
        self.cooldown > 8
    }
    fn inventory_full(&self) -> bool {
        self.items.iter().all(|s| !s.is_empty() && s.count == s.max_stack_size())
    }
}

impl BlockEntityLogic for HopperBlockEntity {
    fn load(&mut self, nbt: &Compound) {
        self.items = vec![ItemStack::EMPTY; 5];
        crate::block_entity::chest::load_items(nbt, &mut self.items);
        self.cooldown = nbt.get("TransferCooldown").and_then(|v| v.as_i32()).unwrap_or(-1);
    }
    fn save(&self, out: &mut Compound) {
        crate::block_entity::chest::save_items(&self.items, out);
        out.insert("TransferCooldown".into(), Tag::Int(self.cooldown));
    }
    fn owned_keys(&self) -> &'static [&'static str] {
        &["Items", "TransferCooldown"]
    }
    fn ticks(&self, _state: BlockState) -> bool {
        true
    }
    fn tick(&mut self, ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
        push_items_tick(ctx, pos, state, self);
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

// ---- the Container view ----------------------------------------------------------------------------

/// A vanilla `Container` in the level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loc {
    /// The block entity at a position (or the ticking hopper itself, see [`Io`]).
    Be(BlockPos),
    /// `ChestBlock.getContainer`: a `CompoundContainer` of the two halves.
    Double(BlockPos, BlockPos),
    /// `ComposterBlock.getContainer`: input (level < 7), output (level 8) or empty.
    ComposterIn(BlockPos),
    ComposterOut(BlockPos),
    ComposterEmpty,
}

/// Level access plus the hopper that is currently ticking (taken out of the level).
pub struct Io<'a, 'c> {
    pub ctx: &'a mut Ctx<'c>,
    pub me: Option<(BlockPos, &'a mut HopperBlockEntity)>,
}

impl Io<'_, '_> {
    fn is_me(&self, pos: BlockPos) -> bool {
        self.me.as_ref().is_some_and(|(p, _)| *p == pos)
    }
    fn be_type(&self, pos: BlockPos) -> Option<&'static str> {
        if self.is_me(pos) {
            return Some("minecraft:hopper");
        }
        self.ctx.level.block_entity(pos).map(|b| b.type_name())
    }
    /// `RandomizableContainerBlockEntity.unpackLootTable(null)` before item access
    fn unpack(&mut self, pos: BlockPos) {
        if !self.is_me(pos) {
            crate::loot::unpack_container(self.ctx, pos, None);
        }
    }
    fn raw_items(&self, pos: BlockPos) -> Vec<ItemStack> {
        if let Some((p, me)) = &self.me
            && *p == pos
        {
            return me.items.clone();
        }
        self.ctx.level.block_entity(pos).and_then(|b| b.logic.container_ref()).cloned().unwrap_or_default()
    }
    fn raw_get(&self, pos: BlockPos, slot: usize) -> ItemStack {
        if let Some((p, me)) = &self.me
            && *p == pos
        {
            return me.items.get(slot).cloned().unwrap_or(ItemStack::EMPTY);
        }
        self.ctx
            .level
            .block_entity(pos)
            .and_then(|b| b.logic.container_ref())
            .and_then(|c| c.get(slot).cloned())
            .unwrap_or(ItemStack::EMPTY)
    }
    /// `setItem` (limitSize) + `setChanged` on a block entity container.
    fn raw_set(&mut self, pos: BlockPos, slot: usize, stack: ItemStack) {
        if let Some((p, me)) = &mut self.me
            && *p == pos
        {
            let mut s = stack.normalized();
            s.limit_size(s.max_stack_size().min(99));
            if slot < me.items.len() {
                me.items[slot] = s;
            }
            // setChanged of the ticking hopper: comparator + chunk dirty
            self.ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
            let state = self.ctx.block_state(pos);
            self.ctx.update_neighbour_for_output_signal(pos, state.block());
            return;
        }
        crate::menu::container::set_block_entity_item(self.ctx, pos, slot, stack);
    }
    fn set_changed_at(&mut self, pos: BlockPos) {
        self.ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
        let state = self.ctx.block_state(pos);
        if !state.is_air() {
            self.ctx.update_neighbour_for_output_signal(pos, state.block());
        }
    }

    pub fn size(&self, c: Loc) -> usize {
        match c {
            Loc::Be(p) => self.raw_items(p).len(),
            Loc::Double(a, b) => self.raw_items(a).len() + self.raw_items(b).len(),
            Loc::ComposterIn(_) | Loc::ComposterOut(_) => 1,
            Loc::ComposterEmpty => 0,
        }
    }
    fn split(&self, c: Loc, slot: usize) -> (BlockPos, usize) {
        match c {
            Loc::Double(a, b) => {
                let n = self.raw_items(a).len();
                if slot < n { (a, slot) } else { (b, slot - n) }
            }
            Loc::Be(p) | Loc::ComposterIn(p) | Loc::ComposterOut(p) => (p, slot),
            Loc::ComposterEmpty => (BlockPos::new(0, 0, 0), slot),
        }
    }
    pub fn get(&mut self, c: Loc, slot: usize) -> ItemStack {
        match c {
            Loc::ComposterOut(_) => ItemStack::of("minecraft:bone_meal", 1).unwrap_or(ItemStack::EMPTY),
            Loc::ComposterIn(_) | Loc::ComposterEmpty => ItemStack::EMPTY,
            _ => {
                let (p, s) = self.split(c, slot);
                self.unpack(p);
                self.raw_get(p, s)
            }
        }
    }
    /// vanilla `setItem`
    pub fn set(&mut self, c: Loc, slot: usize, stack: ItemStack) {
        match c {
            Loc::ComposterIn(p) => {
                // ComposterBlock.InputContainer.setChanged → addItem(level, pos, stack)
                if !stack.is_empty() {
                    crate::block::behaviours::composter::insert_item(self.ctx, p, &stack);
                }
            }
            Loc::ComposterOut(p) => {
                if stack.is_empty() {
                    crate::block::behaviours::composter::empty(self.ctx, p);
                }
            }
            Loc::ComposterEmpty => {}
            _ => {
                let (p, s) = self.split(c, slot);
                self.unpack(p);
                self.raw_set(p, s, stack);
            }
        }
    }
    /// vanilla `removeItem(slot, count)` (`ContainerHelper.removeItem` + `setChanged`)
    pub fn remove(&mut self, c: Loc, slot: usize, n: i32) -> ItemStack {
        match c {
            Loc::ComposterOut(p) => {
                crate::block::behaviours::composter::empty(self.ctx, p);
                ItemStack::of("minecraft:bone_meal", 1).unwrap_or(ItemStack::EMPTY)
            }
            Loc::ComposterIn(_) | Loc::ComposterEmpty => ItemStack::EMPTY,
            _ => {
                let (p, s) = self.split(c, slot);
                self.unpack(p);
                let mut cur = self.raw_get(p, s);
                if cur.is_empty() || n <= 0 {
                    return ItemStack::EMPTY;
                }
                let out = cur.split(n);
                self.raw_set(p, s, cur);
                out
            }
        }
    }
    /// Put a stack back without container notifications (vanilla mutates the stack in place:
    /// `itemStack.setCount(originalCount)`).
    pub fn restore(&mut self, c: Loc, slot: usize, stack: ItemStack) {
        if matches!(c, Loc::ComposterIn(_) | Loc::ComposterOut(_) | Loc::ComposterEmpty) {
            return;
        }
        let (p, s) = self.split(c, slot);
        if let Some((mp, me)) = &mut self.me
            && *mp == p
        {
            if s < me.items.len() {
                me.items[s] = stack;
            }
            return;
        }
        if let Some(items) = self.ctx.level.block_entity_mut(p).and_then(|b| b.logic.container())
            && s < items.len()
        {
            items[s] = stack;
        }
    }
    pub fn is_empty(&mut self, c: Loc) -> bool {
        (0..self.size(c)).all(|i| self.get(c, i).is_empty())
    }
    /// vanilla `Container.setChanged`
    pub fn set_changed(&mut self, c: Loc) {
        match c {
            Loc::Be(p) => self.set_changed_at(p),
            Loc::Double(a, b) => {
                self.set_changed_at(a);
                self.set_changed_at(b);
            }
            _ => {}
        }
    }
    fn type_of(&self, c: Loc) -> Option<&'static str> {
        match c {
            Loc::Be(p) => self.be_type(p),
            _ => None,
        }
    }
    /// vanilla `Container.getMaxStackSize()`: 99 for every container mcrs models (the 1-item
    /// containers — jukebox, chiseled bookshelf — are not hopper containers in mcrs yet)
    pub fn max_stack_size(&self, _c: Loc) -> i32 {
        99
    }
    /// `container instanceof CrafterBlockEntity`
    pub fn is_crafter(&self, c: Loc) -> bool {
        self.type_of(c) == Some("minecraft:crafter")
    }
    /// vanilla `Container.canPlaceItem(slot, item)`
    pub fn can_place_item(&mut self, c: Loc, slot: usize, stack: &ItemStack) -> bool {
        match c {
            Loc::ComposterIn(p) => crate::block::behaviours::composter::can_accept(self.ctx, p, stack),
            Loc::ComposterOut(_) | Loc::ComposterEmpty => false,
            _ => match self.type_of(c) {
                Some("minecraft:furnace" | "minecraft:smoker" | "minecraft:blast_furnace") => match slot {
                    2 => false,
                    1 => {
                        let fuel = self.get(c, 1);
                        crate::recipe::furnace::is_fuel_slot_item(stack, &fuel)
                    }
                    _ => true,
                },
                Some("minecraft:brewing_stand") => match slot {
                    4 => crate::menu::brewing::is_fuel(stack),
                    3 => crate::menu::brewing::is_ingredient(stack),
                    _ => crate::menu::brewing::may_place_potion(stack) && self.get(c, slot).is_empty(),
                },
                Some("minecraft:crafter") => {
                    let Loc::Be(p) = c else { return true };
                    crafter_can_place_item(self.ctx, p, slot)
                }
                _ => true,
            },
        }
    }
    /// vanilla `WorldlyContainer.getSlotsForFace` (`None` = not a worldly container)
    pub fn worldly_slots(&self, c: Loc, dir: Direction) -> Option<Vec<usize>> {
        match c {
            Loc::ComposterIn(_) => Some(if dir == Direction::Up { vec![0] } else { vec![] }),
            Loc::ComposterOut(_) => Some(if dir == Direction::Down { vec![0] } else { vec![] }),
            Loc::ComposterEmpty => Some(vec![]),
            _ => match self.type_of(c) {
                Some("minecraft:furnace" | "minecraft:smoker" | "minecraft:blast_furnace") => Some(match dir {
                    Direction::Up => vec![0],
                    Direction::Down => vec![2, 1],
                    _ => vec![1],
                }),
                Some("minecraft:brewing_stand") => Some(match dir {
                    Direction::Up => vec![3],
                    Direction::Down => vec![0, 1, 2, 3],
                    _ => vec![0, 1, 2, 4],
                }),
                Some("minecraft:shulker_box") => Some((0..self.size(c)).collect()),
                _ => None,
            },
        }
    }
    /// vanilla `WorldlyContainer.canPlaceItemThroughFace`
    pub fn can_place_through_face(&mut self, c: Loc, slot: usize, stack: &ItemStack, dir: Option<Direction>) -> bool {
        match c {
            Loc::ComposterIn(p) => dir == Some(Direction::Up) && crate::block::behaviours::composter::can_accept(self.ctx, p, stack),
            Loc::ComposterOut(_) | Loc::ComposterEmpty => false,
            _ => match self.type_of(c) {
                Some("minecraft:furnace" | "minecraft:smoker" | "minecraft:blast_furnace" | "minecraft:brewing_stand") => {
                    self.can_place_item(c, slot, stack)
                }
                Some("minecraft:shulker_box") => crate::menu::container::can_go_in_shulker_box(stack),
                _ => true,
            },
        }
    }
    /// vanilla `WorldlyContainer.canTakeItemThroughFace`
    pub fn can_take_through_face(&self, c: Loc, slot: usize, stack: &ItemStack, dir: Direction) -> bool {
        match c {
            Loc::ComposterOut(_) => dir == Direction::Down && stack.is("minecraft:bone_meal"),
            Loc::ComposterIn(_) | Loc::ComposterEmpty => false,
            _ => match self.type_of(c) {
                Some("minecraft:furnace" | "minecraft:smoker" | "minecraft:blast_furnace") => {
                    !(dir == Direction::Down && slot == 1) || stack.is("minecraft:water_bucket") || stack.is("minecraft:bucket")
                }
                Some("minecraft:brewing_stand") => slot != 3 || stack.is("minecraft:glass_bottle"),
                _ => true,
            },
        }
    }
}

/// vanilla `CrafterBlockEntity.canPlaceItem` (enabled slot, room, and no smaller matching stack
/// in a later enabled slot).
fn crafter_can_place_item(ctx: &Ctx, pos: BlockPos, slot: usize) -> bool {
    let Some(c) = ctx.level.block_entity(pos).and_then(|b| b.logic_as::<crate::menu::crafter::CrafterBlockEntity>()) else { return true };
    if c.disabled.get(slot).copied().unwrap_or(true) {
        return false;
    }
    let s = &c.items[slot];
    if s.count >= s.max_stack_size() && !s.is_empty() {
        return false;
    }
    if s.is_empty() {
        return true;
    }
    let base = s.count;
    for i in slot + 1..9 {
        if c.disabled[i] {
            continue;
        }
        let o = &c.items[i];
        if o.is_empty() || (o.count < base && crate::item::same_item_same_components(o, s)) {
            return false;
        }
    }
    true
}

/// vanilla `HopperBlockEntity.getContainerAt(level, pos)` (block containers only).
pub fn container_at(ctx: &mut Ctx, pos: BlockPos) -> Option<Loc> {
    let state = ctx.block_state(pos);
    let b = state.block();
    if crate::block::registry::is_instance(b, "ComposterBlock") {
        return Some(crate::block::behaviours::composter::container(state, pos));
    }
    let be = ctx.level.block_entity(pos)?;
    be.logic.container_ref()?;
    // LecternBlockEntity keeps its book in a menu-only container; it is not a `Container`
    if be.type_name() == "minecraft:lectern" {
        return None;
    }
    if crate::block::registry::is_instance(b, "ChestBlock") {
        // ChestBlock.getContainer(.., ignoreBeingBlocked = true)
        return match crate::block::behaviours::chest::combine(ctx, state, pos, true) {
            Some((first, Some(second))) => Some(Loc::Double(first, second)),
            Some((first, None)) => Some(Loc::Be(first)),
            None => None,
        };
    }
    Some(Loc::Be(pos))
}

fn can_merge(a: &ItemStack, b: &ItemStack) -> bool {
    a.count <= a.max_stack_size() && crate::item::same_item_same_components(a, b)
}

/// The source of a transfer (for the hopper-to-hopper cooldown rule): its `tickedGameTime` when
/// it is a hopper.
#[derive(Clone, Copy)]
pub enum From {
    Hopper(i64),
    Other,
}

/// vanilla `tryMoveInItem(from, container, stack, slot, direction)`
fn try_move_in_item(io: &mut Io, from: From, c: Loc, mut stack: ItemStack, slot: usize, dir: Option<Direction>) -> ItemStack {
    let current = io.get(c, slot);
    let can = io.can_place_item(c, slot, &stack)
        && (io.worldly_slots(c, Direction::Up).is_none() || io.can_place_through_face(c, slot, &stack, dir));
    if !can {
        return stack;
    }
    let was_empty = io.is_empty(c);
    let mut success = false;
    if current.is_empty() {
        io.set(c, slot, stack);
        stack = ItemStack::EMPTY;
        success = true;
    } else if can_merge(&current, &stack) {
        let space = stack.max_stack_size() - current.count;
        let n = stack.count.min(space);
        stack.shrink(n);
        if n > 0 {
            let mut grown = current;
            grown.grow(n);
            io.set(c, slot, grown);
            success = true;
        }
    }
    if success {
        if was_empty && let Loc::Be(p) = c {
            // the destination is a hopper: start its transfer cooldown
            let ticked = match from {
                From::Hopper(t) => Some(t),
                From::Other => None,
            };
            if let Some(h) = io.ctx.level.block_entity_mut(p).and_then(|b| b.logic_as_mut::<HopperBlockEntity>())
                && !h.is_on_custom_cooldown()
            {
                let skip = if ticked.is_some_and(|t| h.ticked_game_time >= t) { 1 } else { 0 };
                h.cooldown = 8 - skip;
            }
        }
        io.set_changed(c);
    }
    stack
}

/// vanilla `HopperBlockEntity.addItem(from, container, stack, direction)`
pub fn add_item(io: &mut Io, from: From, c: Loc, mut stack: ItemStack, dir: Option<Direction>) -> ItemStack {
    let slots: Vec<usize> = match (io.worldly_slots(c, dir.unwrap_or(Direction::Up)), dir) {
        (Some(s), Some(_)) => s,
        _ => (0..io.size(c)).collect(),
    };
    for slot in slots {
        if stack.is_empty() {
            break;
        }
        stack = try_move_in_item(io, from, c, stack, slot, dir);
    }
    stack
}

fn slots_for(io: &Io, c: Loc, dir: Direction) -> Vec<usize> {
    io.worldly_slots(c, dir).unwrap_or_else(|| (0..io.size(c)).collect())
}

/// vanilla `isFullContainer(container, direction)`
fn is_full_container(io: &mut Io, c: Loc, dir: Direction) -> bool {
    for slot in slots_for(io, c, dir) {
        let s = io.get(c, slot);
        if s.count < s.max_stack_size() || s.is_empty() {
            return false;
        }
    }
    true
}

/// vanilla `HopperBlockEntity.pushItemsTick`
pub fn push_items_tick(ctx: &mut Ctx, pos: BlockPos, state: BlockState, me: &mut HopperBlockEntity) {
    me.cooldown -= 1;
    me.ticked_game_time = ctx.world.game_time;
    if !me.is_on_cooldown() {
        me.cooldown = 0;
        try_move_items(ctx, pos, state, me, None);
    }
}

/// vanilla `tryMoveItems(level, pos, state, entity, action)`; `entity_item` = the
/// `entityInside` action (an item entity) instead of `suckInItems`.
fn try_move_items(
    ctx: &mut Ctx,
    pos: BlockPos,
    state: BlockState,
    me: &mut HopperBlockEntity,
    entity_item: Option<(&mut crate::entity::EntityBase, &mut crate::entity::types::item::ItemEntity)>,
) -> bool {
    if me.is_on_cooldown() || !crate::block::props::ENABLED.bool(state) {
        return false;
    }
    let mut changed = false;
    let facing = crate::block::props::FACING.dir(state).unwrap_or(Direction::Down);
    if me.items.iter().any(|s| !s.is_empty()) {
        changed = eject_items(ctx, pos, facing, me);
    }
    if !me.inventory_full() {
        changed |= match entity_item {
            Some((base, item)) => {
                let mut io = Io { ctx, me: Some((pos, me)) };
                add_item_entity_direct(&mut io, Loc::Be(pos), base, item)
            }
            None => suck_in_items(ctx, pos, me),
        };
    }
    if changed {
        me.cooldown = 8;
        // setChanged(level, pos, state)
        ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
        ctx.update_neighbour_for_output_signal(pos, state.block());
        return true;
    }
    false
}

/// vanilla `ejectItems`
fn eject_items(ctx: &mut Ctx, pos: BlockPos, facing: Direction, me: &mut HopperBlockEntity) -> bool {
    let target = pos.relative(facing);
    let Some(c) = container_at(ctx, target) else { return false };
    let dir = facing.opposite();
    let ticked = me.ticked_game_time;
    let mut io = Io { ctx, me: Some((pos, me)) };
    if is_full_container(&mut io, c, dir) {
        return false;
    }
    for slot in 0..5 {
        let item = io.get(Loc::Be(pos), slot);
        if item.is_empty() {
            continue;
        }
        let moved = io.remove(Loc::Be(pos), slot, 1);
        let result = add_item(&mut io, From::Hopper(ticked), c, moved, Some(dir));
        if result.is_empty() {
            io.set_changed(c);
            return true;
        }
        // itemStack.setCount(originalCount); setItem when it had been emptied
        if item.count == 1 {
            io.set(Loc::Be(pos), slot, item);
        } else {
            io.restore(Loc::Be(pos), slot, item);
        }
    }
    false
}

/// vanilla `suckInItems(level, hopper)`
fn suck_in_items(ctx: &mut Ctx, pos: BlockPos, me: &mut HopperBlockEntity) -> bool {
    let above = pos.above();
    let state = ctx.block_state(above);
    if let Some(c) = container_at(ctx, above) {
        let mut io = Io { ctx, me: Some((pos, me)) };
        for slot in slots_for(&io, c, Direction::Down) {
            if try_take_in_item_from_slot(&mut io, pos, c, slot, Direction::Down) {
                return true;
            }
        }
        return false;
    }
    // isGridAligned && full collision cube && not #does_not_block_hoppers
    let full = crate::physics::shape::default_collision(state, above.x, above.y, above.z).is_full_block || is_full_cube(state);
    let blocked = full && !ctx.block_in_tag("minecraft:does_not_block_hoppers", state.block());
    if blocked {
        return false;
    }
    let aabb = crate::physics::Aabb::new(
        pos.x as f64,
        pos.y as f64 + 0.6875,
        pos.z as f64,
        pos.x as f64 + 1.0,
        pos.y as f64 + 2.0,
        pos.z as f64 + 1.0,
    );
    let mut handles = Vec::new();
    let item_kind = crate::entity::types::kind("minecraft:item");
    ctx.level.entities.query(&aabb, |h, e| {
        if e.base.kind == item_kind && e.base.removed.is_none() {
            handles.push(h);
        }
        true
    });
    let mut io = Io { ctx, me: Some((pos, me)) };
    for h in handles {
        if add_item_entity(&mut io, Loc::Be(pos), h) {
            return true;
        }
    }
    false
}

fn is_full_cube(s: BlockState) -> bool {
    let shapes = s.collision_shapes();
    shapes.len() == 1 && shapes[0].min == [0.0; 3] && shapes[0].max == [1.0; 3]
}

/// vanilla `tryTakeInItemFromSlot(hopper, container, slot, direction)`
fn try_take_in_item_from_slot(io: &mut Io, me_pos: BlockPos, c: Loc, slot: usize, dir: Direction) -> bool {
    let item = io.get(c, slot);
    if item.is_empty() {
        return false;
    }
    // canTakeItemFromContainer: Container.canTakeItem (true) + worldly face rule
    if io.worldly_slots(c, dir).is_some() && !io.can_take_through_face(c, slot, &item, dir) {
        return false;
    }
    let taken = io.remove(c, slot, 1);
    let result = add_item(io, From::Other, Loc::Be(me_pos), taken, None);
    if result.is_empty() {
        io.set_changed(c);
        return true;
    }
    // itemStack.setCount(originalCount); originalCount == 1 → container.setItem(slot, itemStack)
    if item.count == 1 {
        io.set(c, slot, item);
    } else {
        io.restore(c, slot, item);
    }
    false
}

/// vanilla `HopperBlockEntity.entityInside`: an item entity inside the hopper's block whose box
/// reaches the suck area is offered through `tryMoveItems` (eject first, then this item).
pub fn entity_inside(ctx: &mut Ctx, pos: BlockPos, e: &mut crate::entity::EntityBase, logic: &mut dyn crate::entity::EntityLogic) {
    let Some(item) = logic.as_any_mut().downcast_mut::<crate::entity::types::item::ItemEntity>() else { return };
    if item.item.is_empty() || e.removed.is_some() {
        return;
    }
    // getSuckAabb = Block.column(16, 11, 32): y 11/16 .. 2 above the hopper's position
    let suck = crate::physics::Aabb::new(
        pos.x as f64,
        pos.y as f64 + 0.6875,
        pos.z as f64,
        pos.x as f64 + 1.0,
        pos.y as f64 + 2.0,
        pos.z as f64 + 1.0,
    );
    if !e.bb().intersects(&suck) {
        return;
    }
    let Some(mut be) = ctx.level.take_block_entity(pos) else { return };
    let state = ctx.block_state(pos);
    if let Some(me) = be.logic.as_any_mut().downcast_mut::<HopperBlockEntity>() {
        try_move_items(ctx, pos, state, me, Some((e, item)));
    }
    ctx.level.put_back_block_entity(be);
}

/// vanilla `addItem(container, itemEntity)` for an item entity being ticked (not in the store)
fn add_item_entity_direct(
    io: &mut Io,
    c: Loc,
    base: &mut crate::entity::EntityBase,
    item: &mut crate::entity::types::item::ItemEntity,
) -> bool {
    let copy = item.item.clone();
    let result = add_item(io, From::Other, c, copy, None);
    if result.is_empty() {
        item.set_item(base, ItemStack::EMPTY);
        base.discard();
        true
    } else {
        item.set_item(base, result);
        false
    }
}

/// vanilla `addItem(container, itemEntity)`
fn add_item_entity(io: &mut Io, c: Loc, h: crate::entity::Handle) -> bool {
    let Some(stack) =
        io.ctx.level.entities.get(h).and_then(|e| e.logic_as::<crate::entity::types::item::ItemEntity>()).map(|i| i.item.clone())
    else {
        return false;
    };
    if stack.is_empty() {
        return false;
    }
    let result = add_item(io, From::Other, c, stack, None);
    let done = result.is_empty();
    if let Some(e) = io.ctx.level.entities.get_mut(h) {
        let crate::entity::Entity { base, logic } = &mut *e;
        if let Some(it) = logic.as_any_mut().downcast_mut::<crate::entity::types::item::ItemEntity>() {
            it.set_item(base, if done { ItemStack::EMPTY } else { result });
        }
        if done {
            base.discard();
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use crate::block::testkit::TestWorld;

    fn items(w: &TestWorld, x: i32, y: i32, z: i32) -> Vec<(String, i32)> {
        let p = mc_protocol::types::BlockPos::new(x, y, z);
        w.g.levels[0]
            .block_entity(p)
            .and_then(|b| b.logic.container_ref())
            .map(|c| c.iter().filter(|s| !s.is_empty()).map(|s| (s.item_name().to_owned(), s.count)).collect())
            .unwrap_or_default()
    }

    /// chest → hopper → hopper → chest: 10 items arrive below after the 8-tick cooldowns; a
    /// composter fed by a hopper fills up.
    #[test]
    fn hoppers_move_items_down_a_chain() {
        let Some(mut w) = TestWorld::flat(1) else { return };
        let y = -60;
        w.run(&format!("setblock 0 {} 0 minecraft:chest{{Items:[{{Slot:0b,id:\"minecraft:cobblestone\",count:10}}]}}", y + 3));
        w.run(&format!("setblock 0 {} 0 minecraft:hopper[facing=down]", y + 2));
        w.run(&format!("setblock 0 {} 0 minecraft:hopper[facing=down]", y + 1));
        w.run(&format!("setblock 0 {y} 0 minecraft:chest"));
        w.ticks(200);
        assert_eq!(items(&w, 0, y + 3, 0), vec![]);
        assert_eq!(items(&w, 0, y, 0), vec![("minecraft:cobblestone".to_owned(), 10)]);
        // composter fed from a hopper above (wheat seeds: 30 % per item)
        w.run(&format!("setblock 4 {} 0 minecraft:hopper[facing=down]{{Items:[{{Slot:0b,id:\"minecraft:pumpkin\",count:20}}]}}", y + 1));
        w.run(&format!("setblock 4 {y} 0 minecraft:composter"));
        w.ticks(220);
        let level = crate::block::props::LEVEL.int(w.block(4, y, 0));
        assert!(level >= 7, "composter level {level}");
    }

    /// An item lying in the bowl of a hopper covered by a full block (no `suckInItems`) is
    /// collected through `HopperBlock.entityInside`.
    #[test]
    fn hopper_collects_an_item_in_its_bowl() {
        let Some(mut w) = TestWorld::flat(1) else { return };
        let y = -60;
        w.run(&format!("setblock 0 {y} 0 minecraft:hopper[facing=down]"));
        w.run(&format!(
            "summon minecraft:item 0.5 {} 0.5 {{Item:{{id:\"minecraft:diamond\",count:3}},Motion:[0.0,0.0,0.0]}}",
            y as f64 + 0.75
        ));
        w.run(&format!("setblock 0 {} 0 minecraft:stone", y + 1));
        w.ticks(12);
        assert_eq!(items(&w, 0, y, 0), vec![("minecraft:diamond".to_owned(), 3)]);
    }
}
