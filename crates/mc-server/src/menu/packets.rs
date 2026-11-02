//! Serverbound menu / recipe book / advancement packets (vanilla
//! `ServerGamePacketListenerImpl.handleContainerButtonClick`, `handleRenameItem`,
//! `handleSetBeaconPacket`, `handleContainerSlotStateChanged`,
//! `handleRecipeBookChangeSettingsPacket`, ...), dispatched from `game/handlers.rs`.
//!
//! OWNERSHIP: agent C.

use std::time::Instant;

use mc_protocol::Component;
use mc_protocol::packets::play::Serverbound as Sb;

use super::MenuKind;
use crate::game::Game;

/// Run `f` on the open container menu (not the inventory menu) if it is still valid.
fn with_open_menu(g: &mut Game, i: usize, f: impl FnOnce(&mut super::Menu, &mut crate::game::ctx::Ctx, usize)) {
    let li = g.players[i].level;
    let mut ctx = g.ctx(li);
    let Some(mut m) = ctx.players[i].container_menu.take() else { return };
    if !m.still_valid(&ctx, i) {
        tracing::debug!("Player {} interacted with invalid menu", ctx.players[i].profile.name);
    } else {
        f(&mut m, &mut ctx, i);
    }
    if ctx.players[i].container_menu.is_none() {
        ctx.players[i].container_menu = Some(m);
    }
}

pub fn handle(g: &mut Game, i: usize, packet: Sb) {
    match packet {
        Sb::ContainerButtonClick(c) => {
            // vanilla handleContainerButtonClick
            g.players[i].last_action = Instant::now();
            let open = g.players[i].container_menu.as_ref().map(|m| m.container_id);
            if open != Some(c.container_id) || g.players[i].is_spectator() {
                return;
            }
            with_open_menu(g, i, |m, ctx, i| {
                if m.click_menu_button(ctx, i, c.button_id) {
                    m.broadcast_changes(ctx, i);
                }
            });
            g.apply_deferred();
        }
        Sb::RenameItem(r) => with_open_menu(g, i, |m, ctx, i| {
            if matches!(m.kind, MenuKind::Anvil { .. }) {
                super::combiner::set_item_name(m, ctx, i, &r.name);
            }
        }),
        Sb::SetBeacon(b) => {
            let mut invalid = false;
            with_open_menu(g, i, |m, ctx, i| {
                if matches!(m.kind, MenuKind::Beacon { .. }) && !super::beacon::update_effects(m, ctx, i, b.primary, b.secondary) {
                    invalid = true;
                }
            });
            if invalid {
                tracing::warn!("Player {} tried to set invalid beacon effects", g.players[i].profile.name);
                crate::game::handlers::kick(g, i, Component::translatable("multiplayer.disconnect.generic", vec![]));
            }
        }
        Sb::ContainerSlotStateChanged(s) => {
            let open = g.players[i].container_menu.as_ref().map(|m| m.container_id);
            if g.players[i].is_spectator() || open != Some(s.container_id) {
                return;
            }
            let li = g.players[i].level;
            let mut ctx = g.ctx(li);
            if let Some(m) = ctx.players[i].container_menu.take() {
                if matches!(m.kind, MenuKind::Crafter { .. }) {
                    super::crafter::set_slot_state(&m, &mut ctx, i, s.slot_id, s.new_state);
                }
                ctx.players[i].container_menu = Some(m);
            }
        }
        Sb::RecipeBookChangeSettings(s) => {
            // vanilla ServerRecipeBook.setBookSetting (RecipeBookType ordinal → NBT keys)
            let keys = match s.book_type {
                0 => ("isGuiOpen", "isFilteringCraftable"),
                1 => ("isFurnaceGuiOpen", "isFurnaceFilteringCraftable"),
                2 => ("isBlastingFurnaceGuiOpen", "isBlastingFurnaceFilteringCraftable"),
                3 => ("isSmokerGuiOpen", "isSmokerFilteringCraftable"),
                _ => return,
            };
            let id = g.players[i].profile.id;
            crate::advancement::recipe_book::with(&id, |b| {
                b.settings.insert(keys.0.into(), mc_nbt::Tag::Byte(s.is_open as i8));
                b.settings.insert(keys.1.into(), mc_nbt::Tag::Byte(s.is_filtering as i8));
            });
        }
        Sb::RecipeBookSeenRecipe(r) => {
            // vanilla handleRecipeBookSeenRecipePacket: removeHighlight of the display's recipe
            let id = g.players[i].profile.id;
            crate::advancement::recipe_book::seen_display(&id, r.recipe);
        }
        Sb::PlaceRecipe(_) => tracing::debug!("unimplemented: recipe book placement (place recipe ignored)"),
        Sb::SelectTrade(t) => with_open_menu(g, i, |m, ctx, i| {
            if matches!(m.kind, super::MenuKind::Merchant { .. }) {
                super::merchant::select_trade(m, ctx, i, t.item);
            }
        }),
        Sb::SelectBundleItem(_) => tracing::debug!("unimplemented: bundle item selection"),
        Sb::SeenAdvancements(_) => tracing::debug!("unimplemented: advancement tabs"),
        Sb::EditBook(_) => tracing::debug!("unimplemented: book editing"),
        _ => {}
    }
}
