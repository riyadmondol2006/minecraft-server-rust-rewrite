//! vanilla `LecternMenu` over `LecternBlockEntity` (`Book`, `Page`): page buttons (1 previous,
//! 2 next, 100+n jump) and taking the book (button 3).
//!
//! OWNERSHIP: agent C.

use mc_data::BlockState;
use mc_nbt::{Compound, Tag};
use mc_protocol::types::BlockPos;

use super::{Menu, MenuKind, Slot, SlotKind};
use crate::block_entity::BlockEntityLogic;
use crate::game::ctx::Ctx;
use crate::item::ItemStack;

/// vanilla `LecternBlockEntity` (one book + page)
#[derive(Default)]
pub struct LecternBlockEntity {
    /// the book, kept in `items[0]` so the menu slot reads it through `container()`
    pub items: Vec<ItemStack>,
    pub page: i32,
    pub page_count: i32,
}

/// vanilla `LecternBlockEntity.getPageCount` (written or writable book pages)
pub fn page_count(book: &ItemStack) -> i32 {
    let pages = |n: &str| {
        book.component(n).and_then(|t| t.as_compound().and_then(|c| c.get("pages")).and_then(|p| p.as_list().map(|l| l.len() as i32)))
    };
    pages("minecraft:written_book_content").or_else(|| pages("minecraft:writable_book_content")).unwrap_or(0)
}

impl LecternBlockEntity {
    pub fn new() -> Self {
        LecternBlockEntity { items: vec![ItemStack::EMPTY], page: 0, page_count: 0 }
    }
    pub fn book(&self) -> &ItemStack {
        &self.items[0]
    }
    /// vanilla `setBook` (page reset, page count)
    pub fn set_book(&mut self, book: ItemStack) {
        self.page_count = page_count(&book);
        self.items[0] = book;
        self.page = 0;
    }
    /// vanilla `setPage` (clamped); returns whether it changed
    pub fn set_page(&mut self, page: i32) -> bool {
        let p = page.clamp(0, (self.page_count - 1).max(0));
        if p != self.page {
            self.page = p;
            return true;
        }
        false
    }
    /// vanilla `getRedstoneSignal`
    pub fn redstone_signal(&self) -> i32 {
        let progress = if self.page_count > 1 { self.page as f32 / (self.page_count as f32 - 1.0) } else { 1.0 };
        crate::physics::floor((progress * 14.0) as f64) + if self.book().is_empty() { 0 } else { 1 }
    }
}

impl BlockEntityLogic for LecternBlockEntity {
    fn load(&mut self, nbt: &Compound) {
        let book = nbt.get("Book").and_then(|t| t.as_compound()).and_then(ItemStack::from_nbt).unwrap_or(ItemStack::EMPTY);
        self.items = vec![ItemStack::EMPTY];
        self.page_count = page_count(&book);
        self.items[0] = book;
        let p = nbt.get("Page").and_then(|v| v.as_i32()).unwrap_or(0);
        self.page = p.clamp(0, (self.page_count - 1).max(0));
    }
    fn save(&self, out: &mut Compound) {
        if let Some(c) = self.book().to_nbt() {
            out.insert("Book".into(), Tag::Compound(c));
            out.insert("Page".into(), Tag::Int(self.page));
        }
    }
    fn owned_keys(&self) -> &'static [&'static str] {
        &["Book", "Page"]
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

/// vanilla `LecternMenu(containerId, lectern, data)`: one slot, no player inventory
pub fn lectern_menu(container_id: i32, pos: BlockPos) -> Menu {
    Menu::new(container_id, MenuKind::Lectern { pos }, vec![Slot::be(pos, 0, SlotKind::Display)])
}

fn lectern<'a>(ctx: &'a Ctx, pos: BlockPos) -> Option<&'a LecternBlockEntity> {
    ctx.level.block_entity(pos)?.logic_as::<LecternBlockEntity>()
}

pub fn page(ctx: &Ctx, pos: BlockPos) -> i32 {
    lectern(ctx, pos).map(|l| l.page).unwrap_or(0)
}

/// vanilla `LecternBlock.signalPageChange` (POWERED for 2 ticks)
fn signal_page_change(ctx: &mut Ctx, pos: BlockPos, state: BlockState) {
    if let Some(s) = state.with("powered", "true") {
        ctx.set_block(pos, s, 3);
        ctx.update_neighbors_at(BlockPos::new(pos.x, pos.y - 1, pos.z), s.block());
        ctx.schedule_tick(pos, s.block(), 2);
    }
}

/// vanilla `LecternMenu.clickMenuButton`
pub fn click_menu_button(m: &mut Menu, ctx: &mut Ctx, player: usize, pos: BlockPos, button: i32) -> bool {
    let cur = page(ctx, pos);
    let target = if button >= 100 {
        Some(button - 100)
    } else {
        match button {
            1 => Some(cur - 1),
            2 => Some(cur + 1),
            3 => None,
            _ => return false,
        }
    };
    match target {
        Some(p) => {
            // vanilla setData(0, page) → dataAccess.set → setPage (+ signalPageChange) → broadcastChanges
            let changed =
                ctx.level.block_entity_mut(pos).and_then(|be| be.logic_as_mut::<LecternBlockEntity>()).is_some_and(|l| l.set_page(p));
            if changed {
                ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
                let state = ctx.block_state(pos);
                signal_page_change(ctx, pos, state);
            }
            m.broadcast_ref(ctx, player);
            true
        }
        None => {
            if !ctx.players[player].abilities.may_build {
                return false;
            }
            let book = ctx
                .level
                .block_entity_mut(pos)
                .and_then(|be| be.logic_as_mut::<LecternBlockEntity>())
                .map(|l| {
                    let b = std::mem::replace(&mut l.items[0], ItemStack::EMPTY);
                    l.page = 0;
                    l.page_count = 0;
                    b
                })
                .unwrap_or(ItemStack::EMPTY);
            // vanilla onBookItemRemove → LecternBlock.resetBookState (HAS_BOOK false, POWERED false)
            let state = ctx.block_state(pos);
            if let Some(s) = state.with("has_book", "false").and_then(|s| s.with("powered", "false")) {
                ctx.set_block(pos, s, 3);
                ctx.update_neighbors_at(BlockPos::new(pos.x, pos.y - 1, pos.z), s.block());
            }
            ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
            let mut b = book;
            if !crate::menu::inventory::add(&mut ctx.players[player], &mut b) && !b.is_empty() {
                crate::entity::types::item::drop_from_player(ctx, player, b, false, false);
            }
            true
        }
    }
}
