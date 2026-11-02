//! vanilla `SignBlock` family (standing, wall, ceiling-hanging, wall-hanging): placement and
//! survival of standing/wall signs, opening the editor, text updates from
//! `ServerboundSignUpdatePacket`, editor lease (`playerWhoMayEdit`).
//!
//! Not ported: hanging-sign placement rules (they use the generic placement heuristic), sign
//! applicators (dyes, glow ink, honeycomb — agent C), click-event commands on waxed signs,
//! text filtering.
//!
//! OWNERSHIP: agent B (blocks / redstone / fluids / block entities).

use mc_data::{Block, BlockState};
use mc_nbt::{List, Tag};
use mc_protocol::types::{BlockPos, Direction};

use super::super::shapes::DirExt;
use super::super::{BlockBehaviour, BlockHit, InteractionResult, PlaceContext, StateExt, registry};
use super::placement_waterlogged;
use crate::block_entity::sign::SignBlockEntity;
use crate::game::ctx::{Ctx, sound_source};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Standing,
    Wall,
    CeilingHanging,
    WallHanging,
}

pub struct Sign(Kind);
pub static STANDING: Sign = Sign(Kind::Standing);
pub static WALL: Sign = Sign(Kind::Wall);
pub static CEILING_HANGING: Sign = Sign(Kind::CeilingHanging);
pub static WALL_HANGING: Sign = Sign(Kind::WallHanging);

/// vanilla Java `Math.round(float)`
fn java_round(x: f32) -> i32 {
    ((x as f64) + 0.5).floor() as i32
}

/// vanilla `RotationSegment.convertToSegment(float)` (16 segments)
pub fn rotation_segment(deg: f32) -> i32 {
    java_round(deg * (16.0f32 / 360.0f32)) & 15
}

/// vanilla `RotationSegment.convertToDegrees(int)`
pub fn segment_degrees(seg: i32) -> f32 {
    let d = (seg & 15) as f32 * (360.0f32 / 16.0f32);
    if d >= 180.0 { d - 360.0 } else { d }
}

/// vanilla `Direction.toYRot`
fn to_y_rot(d: Direction) -> f32 {
    ((d.data_2d() & 3) * 90) as f32
}

impl Sign {
    /// vanilla `getYRotationDegrees`
    fn y_rotation(&self, state: BlockState) -> f32 {
        match self.0 {
            Kind::Standing | Kind::CeilingHanging => segment_degrees(state.int_prop("rotation").unwrap_or(0)),
            Kind::Wall | Kind::WallHanging => to_y_rot(super::facing(state).unwrap_or(Direction::North)),
        }
    }
    /// vanilla `getSignHitboxCenterPosition` (wall signs: centre of their shape)
    fn hitbox_center(&self, state: BlockState) -> (f64, f64) {
        if self.0 == Kind::Wall {
            let b = state.outline_shapes();
            if let Some(first) = b.first() {
                let (mut x0, mut z0, mut x1, mut z1) = (first.min[0], first.min[2], first.max[0], first.max[2]);
                for s in b {
                    x0 = x0.min(s.min[0]);
                    z0 = z0.min(s.min[2]);
                    x1 = x1.max(s.max[0]);
                    z1 = z1.max(s.max[2]);
                }
                return ((x0 + x1) / 2.0, (z0 + z1) / 2.0);
            }
        }
        (0.5, 0.5)
    }
}

fn sign_behaviour(b: Block) -> Option<&'static Sign> {
    if registry::is_instance(b, "WallHangingSignBlock") {
        Some(&WALL_HANGING)
    } else if registry::is_instance(b, "CeilingHangingSignBlock") {
        Some(&CEILING_HANGING)
    } else if registry::is_instance(b, "WallSignBlock") {
        Some(&WALL)
    } else if registry::is_instance(b, "StandingSignBlock") {
        Some(&STANDING)
    } else {
        None
    }
}

/// vanilla `SignBlockEntity.getSlotPlayerIsFacing` → `true` = front text.
pub fn player_faces_front(ctx: &Ctx, pos: BlockPos, player: usize) -> bool {
    let state = ctx.block_state(pos);
    let Some(sb) = sign_behaviour(state.block()) else { return true };
    let (ox, oz) = sb.hitbox_center(state);
    let p = &ctx.players[player];
    let xd = p.pos.x - (pos.x as f64 + ox);
    let zd = p.pos.z - (pos.z as f64 + oz);
    let sign_y = sb.y_rotation(state);
    let player_y = (crate::physics::mth_atan2(zd, xd) * 57.2957763671875) as f32 - 90.0;
    crate::physics::degrees_difference_abs(sign_y, player_y) <= 90.0
}

/// vanilla `SignBlock.openTextEdit` → `ServerPlayer.openTextEdit`.
pub fn open_text_edit(ctx: &mut Ctx, player: usize, pos: BlockPos, front: bool) {
    let uuid = ctx.players[player].profile.id;
    let Some(sign) = ctx.level.block_entity_mut(pos).and_then(|be| be.logic_as_mut::<SignBlockEntity>()) else { return };
    sign.player_who_may_edit = Some(uuid);
    let state = ctx.block_state(pos);
    let p = &ctx.players[player];
    p.send(&mc_protocol::packets::play::BlockUpdate { pos, state: state.0 as i32 });
    // 26.3 SignTextSlot: FRONT = 0, BACK = 1
    p.send(&mc_protocol::packets::play::OpenSignEditor { pos, slot: if front { 0 } else { 1 } });
}

/// Text component style keys (vanilla `Style` codec fields).
const STYLE_KEYS: [&str; 11] = [
    "color",
    "shadow_color",
    "bold",
    "italic",
    "underlined",
    "strikethrough",
    "obfuscated",
    "click_event",
    "hover_event",
    "insertion",
    "font",
];

/// vanilla `SignText.hasEditableText`: every line empty or plain literal text.
fn has_editable_text(text: Option<&mc_nbt::Compound>) -> bool {
    let Some(Tag::List(l)) = text.and_then(|t| t.get("messages")) else { return true };
    l.iter().all(|m| match m {
        Tag::String(_) => true,
        Tag::Compound(c) => {
            let inner = if c.len() == 1 { c.get("") } else { None };
            match inner {
                Some(Tag::String(_)) => true,
                Some(Tag::Compound(ic)) => {
                    !ic.contains_key("translate")
                        && !ic.contains_key("score")
                        && !ic.contains_key("selector")
                        && !ic.contains_key("keybind")
                        && !ic.contains_key("nbt")
                        && !ic.contains_key("object")
                }
                Some(_) => false,
                None => {
                    !c.contains_key("translate")
                        && !c.contains_key("score")
                        && !c.contains_key("selector")
                        && !c.contains_key("keybind")
                        && !c.contains_key("nbt")
                        && !c.contains_key("object")
                }
            }
        }
        _ => false,
    })
}

/// vanilla `ChatFormatting.stripFormatting` (`§` + any character).
pub fn strip_formatting(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '§' {
            it.next();
            continue;
        }
        out.push(c);
    }
    out
}

/// vanilla `ServerGamePacketListenerImpl.updateSignText` → `SignBlockEntity.updateSignText`
/// (no text filtering: filtered = raw). Line styles of the current text are kept.
pub fn update_sign_text(ctx: &mut Ctx, player: usize, pos: BlockPos, front: bool, lines: &[String]) {
    if !ctx.is_loaded(pos) {
        return;
    }
    let uuid = ctx.players[player].profile.id;
    let name = ctx.players[player].profile.name.clone();
    let Some(sign) = ctx.level.block_entity_mut(pos).and_then(|be| be.logic_as_mut::<SignBlockEntity>()) else { return };
    if sign.is_waxed || sign.player_who_may_edit != Some(uuid) {
        tracing::warn!("Player {name} just tried to change non-editable sign");
        return;
    }
    let side = if front { &mut sign.front_text } else { &mut sign.back_text };
    let mut text = side.take().unwrap_or_else(crate::block_entity::sign::empty_text);
    let old: Vec<Tag> = match text.get("messages") {
        Some(Tag::List(l)) => l.iter().collect(),
        _ => Vec::new(),
    };
    let mut msgs = Vec::with_capacity(4);
    for (i, line) in lines.iter().take(4).enumerate() {
        let line = strip_formatting(line);
        // vanilla: Component.literal(line).setStyle(old line's style)
        let style: Vec<(String, Tag)> = match old.get(i) {
            Some(Tag::Compound(c)) => {
                c.iter().filter(|(k, _)| STYLE_KEYS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()
            }
            _ => Vec::new(),
        };
        if style.is_empty() {
            msgs.push(Tag::String(line));
        } else {
            let mut c = mc_nbt::Compound::new();
            c.insert("text".into(), Tag::String(line));
            for (k, v) in style {
                c.insert(k, v);
            }
            msgs.push(Tag::Compound(c));
        }
    }
    let list = List::from_tags(msgs);
    text.insert("messages".into(), Tag::List(list));
    text.shift_remove("filtered_messages");
    *side = Some(text);
    sign.player_who_may_edit = None;
    ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
    // vanilla level.sendBlockUpdated → block update + block entity data to viewers
    let state = ctx.block_state(pos);
    ctx.send_block_updated(pos, state, state, 3);
}

impl BlockBehaviour for Sign {
    fn class_name(&self) -> &'static str {
        match self.0 {
            Kind::Standing => "StandingSignBlock",
            Kind::Wall => "WallSignBlock",
            Kind::CeilingHanging => "CeilingHangingSignBlock",
            Kind::WallHanging => "WallHangingSignBlock",
        }
    }
    fn state_for_placement(&self, ctx: &Ctx, place: &PlaceContext, b: Block) -> Option<BlockState> {
        let pos = place.clicked_pos();
        let water = placement_waterlogged(ctx, pos);
        match self.0 {
            Kind::Standing => Some(
                b.default_state()
                    .with_prop("rotation", &rotation_segment(place.rotation() + 180.0).to_string())
                    .with_bool("waterlogged", water),
            ),
            Kind::Wall => {
                let mut s = b.default_state();
                for d in place.nearest_looking_directions() {
                    if d.is_horizontal() {
                        s = s.with_prop("facing", d.opposite().name());
                        if self.can_survive(s, ctx, pos) {
                            return Some(s.with_bool("waterlogged", water));
                        }
                    }
                }
                None
            }
            Kind::CeilingHanging | Kind::WallHanging => super::super::place::legacy_placement_state(ctx, place, b),
        }
    }
    fn can_survive(&self, state: BlockState, ctx: &Ctx, pos: BlockPos) -> bool {
        match self.0 {
            Kind::Standing => ctx.block_state(BlockPos::new(pos.x, pos.y - 1, pos.z)).physical().solid,
            Kind::Wall => {
                let f = super::facing(state).unwrap_or(Direction::North);
                ctx.block_state(pos.relative(f.opposite())).physical().solid
            }
            _ => true,
        }
    }
    fn update_shape(&self, state: BlockState, ctx: &mut Ctx, pos: BlockPos, dir: Direction, _np: BlockPos, _n: BlockState) -> BlockState {
        super::tick_water_if_waterlogged(ctx, state, pos);
        let dies = match self.0 {
            Kind::Standing => dir == Direction::Down && !self.can_survive(state, ctx, pos),
            Kind::Wall => Some(dir.opposite()) == super::facing(state) && !self.can_survive(state, ctx, pos),
            _ => false,
        };
        if dies { BlockState::AIR } else { state }
    }
    /// vanilla SignBlock.useItemOn: applicators (dye, ink, honeycomb) are agent C's.
    fn use_item_on(
        &self,
        item: &crate::item::ItemStack,
        _s: BlockState,
        _ctx: &mut Ctx,
        _p: BlockPos,
        _pl: usize,
        _m: bool,
        _h: &BlockHit,
    ) -> InteractionResult {
        if !item.is_empty() && registry::item_is_instance(item.item, "SignApplicator") {
            tracing::warn!("unimplemented: sign applicators (dye/glow ink/honeycomb)");
        }
        InteractionResult::TryEmptyHandInteraction
    }
    fn use_without_item(&self, _state: BlockState, ctx: &mut Ctx, pos: BlockPos, player: usize, _hit: &BlockHit) -> InteractionResult {
        let uuid = ctx.players[player].profile.id;
        let Some(sign) = ctx.level.block_entity(pos).and_then(|be| be.logic_as::<SignBlockEntity>()) else {
            return InteractionResult::Pass;
        };
        let (waxed, editor) = (sign.is_waxed, sign.player_who_may_edit);
        let front = player_faces_front(ctx, pos, player);
        let editable = has_editable_text(if front { sign.front_text.as_ref() } else { sign.back_text.as_ref() });
        if waxed {
            ctx.play_block_sound(None, pos, "minecraft:block.sign.waxed_interact_fail", sound_source::BLOCKS, 1.0, 1.0);
            return InteractionResult::SuccessServer;
        }
        let other_editing = editor.is_some_and(|e| e != uuid);
        if !other_editing && ctx.players[player].abilities.may_build && editable {
            open_text_edit(ctx, player, pos, front);
            return InteractionResult::SuccessServer;
        }
        InteractionResult::Pass
    }
}
