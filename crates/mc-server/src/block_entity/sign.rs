//! vanilla `SignBlockEntity`: front/back text (kept in persistent form), waxed flag; update tag
//! = `saveCustomOnly` (sent in chunk packets and BlockEntityData). Editing goes through
//! `ServerboundSignUpdatePacket` (see `game/handlers.rs`), unfiltered (text filtering is not
//! implemented).
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use std::any::Any;

use mc_nbt::{Compound, List, Tag};

use super::BlockEntityLogic;

#[derive(Default)]
pub struct SignBlockEntity {
    pub front_text: Option<Compound>,
    pub back_text: Option<Compound>,
    pub is_waxed: bool,
    /// vanilla playerWhoMayEdit (not saved)
    pub player_who_may_edit: Option<uuid::Uuid>,
}

/// vanilla SignText.EMPTY as saved: four empty messages, black, no glow.
pub fn empty_text() -> Compound {
    let mut c = Compound::new();
    c.insert("messages".into(), Tag::List(List::String(vec![String::new(); 4])));
    c.insert("color".into(), Tag::String("black".into()));
    c.insert("has_glowing_text".into(), Tag::Byte(0));
    c
}

impl SignBlockEntity {
    /// Set the four lines of one side as plain literal text (vanilla `setMessages`).
    pub fn set_lines(&mut self, front: bool, lines: &[String]) {
        let side = if front { &mut self.front_text } else { &mut self.back_text };
        let mut t = side.take().unwrap_or_else(empty_text);
        t.insert("messages".into(), Tag::List(List::String(lines.iter().take(4).cloned().collect())));
        *side = Some(t);
    }
}

impl BlockEntityLogic for SignBlockEntity {
    fn load(&mut self, nbt: &Compound) {
        self.front_text = nbt.get("front_text").and_then(|t| t.as_compound()).cloned();
        self.back_text = nbt.get("back_text").and_then(|t| t.as_compound()).cloned();
        self.is_waxed = nbt.get("is_waxed").and_then(|t| t.as_bool()).unwrap_or(false);
    }
    fn save(&self, out: &mut Compound) {
        out.insert("front_text".into(), Tag::Compound(self.front_text.clone().unwrap_or_else(empty_text)));
        out.insert("back_text".into(), Tag::Compound(self.back_text.clone().unwrap_or_else(empty_text)));
        out.insert("is_waxed".into(), Tag::Byte(self.is_waxed as i8));
    }
    fn owned_keys(&self) -> &'static [&'static str] {
        &["front_text", "back_text", "is_waxed"]
    }
    fn update_tag(&self, raw: &Compound) -> Option<Compound> {
        // saveCustomOnly: everything the block entity saves (no metadata/components)
        let mut c = raw.clone();
        c.shift_remove("components");
        Some(c)
    }
    fn sends_update_packet(&self) -> bool {
        true
    }
    /// vanilla SignBlock.getTicker → SignBlockEntity.tick (editor lease cleanup)
    fn ticks(&self, _state: mc_data::BlockState) -> bool {
        true
    }
    fn tick(&mut self, ctx: &mut crate::game::ctx::Ctx, pos: mc_protocol::types::BlockPos, _state: mc_data::BlockState) {
        // vanilla clearInvalidPlayerWhoMayEdit: editor gone or out of range (+4 blocks)
        if let Some(u) = self.player_who_may_edit {
            let li = ctx.li;
            let near = ctx
                .players
                .iter()
                .any(|p| p.profile.id == u && p.level == li && !p.removed && p.within_block_range(pos.x, pos.y, pos.z, 4.0));
            if !near {
                self.player_who_may_edit = None;
            }
        }
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}
