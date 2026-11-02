//! vanilla `ChestMenu` (one or two chests) and `ServerPlayer.openMenu / closeContainer /
//! doCloseContainer`.
//!
//! OWNERSHIP: agent C (inventories / crafting / recipes / loot / commands / advancements).

use mc_protocol::Component;
use mc_protocol::packets::play;
use mc_protocol::types::BlockPos;

use super::{Menu, MenuKind, Slot, SlotKind, Source};
use crate::block_entity::chest::CHEST_SIZE;
use crate::game::ctx::Ctx;

/// vanilla `ChestMenu(type, containerId, inventory, container, rows)`: the container's slots,
/// then the 27 main inventory slots, then the hotbar (`addStandardInventorySlots`).
pub fn chest_menu(container_id: i32, first: BlockPos, second: Option<BlockPos>) -> Menu {
    let rows: u8 = if second.is_some() { 6 } else { 3 };
    let mut slots = Vec::with_capacity(rows as usize * 9 + 36);
    for i in 0..rows as usize * 9 {
        // vanilla CompoundContainer: first chest, then the second
        let (pos, j) = if i < CHEST_SIZE { (first, i) } else { (second.unwrap_or(first), i - CHEST_SIZE) };
        slots.push(Slot { source: Source::BlockEntity(pos, j), kind: SlotKind::Normal });
    }
    for i in 9..36 {
        slots.push(Slot { source: Source::Player(i), kind: SlotKind::Normal });
    }
    for i in 0..9 {
        slots.push(Slot { source: Source::Player(crate::game::player::HOTBAR_START + i), kind: SlotKind::Normal });
    }
    Menu::new(container_id, MenuKind::Chest { rows, first, second }, slots)
}

/// vanilla `ServerPlayer.openMenu` for a menu built by `make(container_id)`; `None` from
/// `make` means the provider refused (locked chest). Returns the container id.
pub fn open_menu(ctx: &mut Ctx, player: usize, title: Component, make: impl FnOnce(&mut Ctx, i32) -> Option<Menu>) -> Option<i32> {
    if ctx.players[player].container_menu.is_some() {
        close_container(ctx, player);
    }
    // vanilla nextContainerCounter
    let p = &mut ctx.players[player];
    p.container_counter = p.container_counter % 100 + 1;
    let id = p.container_counter;
    let mut menu = make(ctx, id)?;
    // vanilla RandomizableContainerBlockEntity.createMenu → unpackLootTable(player) (for a
    // double chest: both halves, first then second)
    let mut seen: Vec<BlockPos> = Vec::new();
    for s in &menu.slots {
        if let Source::BlockEntity(pos, _) = s.source
            && !seen.contains(&pos)
        {
            seen.push(pos);
            crate::loot::unpack_container(ctx, pos, Some(player));
        }
    }
    let Some(menu_type) = menu.kind.menu_type().and_then(|n| mc_data::registries::MENU.id_of(n)) else {
        tracing::warn!("menu type of {:?} missing from the registry", menu.kind);
        return None;
    };
    ctx.players[player].send(&play::OpenScreen { container_id: id, menu: menu_type as i32, title });
    // vanilla initMenu → setSynchronizer → sendAllDataToRemote
    menu.send_all_data_to_remote(ctx, player);
    ctx.players[player].container_menu = Some(menu);
    Some(id)
}

/// vanilla `ServerPlayer.closeContainer` (server-initiated: tells the client).
pub fn close_container(ctx: &mut Ctx, player: usize) {
    let id = ctx.players[player].container_menu.as_ref().map(|m| m.container_id).unwrap_or(0);
    ctx.players[player].send(&play::ContainerCloseC { container_id: id });
    do_close_container(ctx, player);
}

/// vanilla `ServerPlayer.doCloseContainer` (client closed it, or after `close_container`).
pub fn do_close_container(ctx: &mut Ctx, player: usize) {
    let Some(mut menu) = ctx.players[player].container_menu.take() else {
        // vanilla: containerMenu == inventoryMenu → removed() still runs (drops the carried
        // item back into the inventory and clears the crafting grid)
        let mut inv = std::mem::replace(&mut ctx.players[player].inventory_menu, Menu::new(0, MenuKind::Inventory, Vec::new()));
        inv.removed(ctx, player);
        ctx.players[player].inventory_menu = inv;
        return;
    };
    menu.removed(ctx, player);
    // vanilla inventoryMenu.transferState(containerMenu)
    let mut inv = std::mem::replace(&mut ctx.players[player].inventory_menu, Menu::new(0, MenuKind::Inventory, Vec::new()));
    inv.transfer_state(&menu);
    ctx.players[player].inventory_menu = inv;
}

/// vanilla `BaseContainerBlockEntity.getDisplayName` (custom name or the default).
pub fn container_title(ctx: &Ctx, pos: BlockPos, default_key: &str) -> Component {
    custom_name(ctx, pos).unwrap_or_else(|| Component::translatable(default_key, vec![]))
}

/// The `CustomName` of a block entity, if any (vanilla `hasCustomName`).
pub fn custom_name(ctx: &Ctx, pos: BlockPos) -> Option<Component> {
    let be = ctx.level.block_entity(pos)?;
    let t = be.raw.get("CustomName")?;
    Component::from_nbt(t).ok()
}

/// vanilla `BaseContainerBlockEntity.canUnlock(player, lock, displayName)`: no `lock`, a
/// spectator, or a main-hand item matching the lock's item predicate opens the container;
/// otherwise the "locked" message and sound.
pub fn can_unlock(ctx: &mut Ctx, player: usize, pos: BlockPos, title: &Component) -> bool {
    let Some(lock) = ctx.level.block_entity(pos).and_then(|be| be.raw.get("lock").cloned()) else { return true };
    if ctx.players[player].is_spectator() {
        return true;
    }
    let res = crate::item::resources::get();
    let tags = crate::predicate::Tags::from_resources(&res);
    let json = crate::item::json_nbt::nbt_to_json(&lock);
    let held = ctx.players[player].held_item().clone();
    match crate::predicate::ItemPredicate::parse(&json, &tags) {
        Ok(p) if p.test(&held) => return true,
        Ok(_) => {}
        Err(e) => tracing::warn!("invalid container lock at {pos:?}: {e}"),
    }
    ctx.players[player]
        .send(&play::SystemChat { content: Component::translatable("container.isLocked", vec![title.clone()]), overlay: true });
    let at = mc_protocol::types::Vec3::new(ctx.players[player].pos.x, ctx.players[player].pos.y, ctx.players[player].pos.z);
    ctx.play_sound(None, at, "minecraft:block.chest.locked", crate::game::ctx::sound_source::BLOCKS, 1.0, 1.0);
    false
}
