//! vanilla `BlockPlaceContext` and the block-item placement flow (`BlockItem.useOn/place`,
//! `StandingAndWallBlockItem`, `DoubleHighBlockItem`, `SignItem`).
//!
//! OWNERSHIP: agent B (placement rules of blocks) / agent C (item use of non-block items).
//!
//! Blocks whose class has no ported `getStateForPlacement` use [`legacy_placement_state`]: the
//! generic property heuristic mcrs used before the behaviour framework (axis, facing, half,
//! slab type, waterlogged). It is an approximation, not vanilla; porting a class's
//! `getStateForPlacement` into its behaviour replaces it for that class.

use mc_data::properties::Item;
use mc_data::{Block, BlockState};
use mc_protocol::types::{BlockPos, Direction, Vec3};

use super::shapes::DirExt;
use super::{BlockHit, InteractionResult, StateExt, behaviour, flags, registry};
use crate::game::ctx::{Ctx, sound_source};
use crate::item::ItemStack;
use crate::physics::Aabb;

/// vanilla `BlockPlaceContext` (+ `UseOnContext`).
#[derive(Clone, Debug)]
pub struct PlaceContext {
    /// Placing player (index into `ctx.players`), `None` for dispensers/tests.
    pub player: Option<usize>,
    pub main_hand: bool,
    pub item: ItemStack,
    pub hit: BlockHit,
    pub replace_clicked: bool,
    relative_pos: BlockPos,
    pub y_rot: f32,
    pub x_rot: f32,
    pub secondary_use: bool,
}

impl PlaceContext {
    /// vanilla `new BlockPlaceContext(level, player, hand, item, hit)`.
    pub fn new(ctx: &Ctx, player: Option<usize>, main_hand: bool, item: ItemStack, hit: BlockHit) -> PlaceContext {
        let (y_rot, x_rot, secondary_use) = player
            .map(|i| (ctx.players[i].y_rot, ctx.players[i].x_rot, ctx.players[i].is_secondary_use_active()))
            .unwrap_or((0.0, 0.0, false));
        let mut c = PlaceContext {
            player,
            main_hand,
            item,
            hit,
            replace_clicked: true,
            relative_pos: hit.pos.relative(hit.face),
            y_rot,
            x_rot,
            secondary_use,
        };
        let clicked = ctx.block_state(hit.pos);
        c.replace_clicked = behaviour(clicked.block()).can_be_replaced(clicked, &c);
        c
    }
    /// vanilla `BlockPlaceContext.at(context, pos, direction)`
    pub fn at(&self, ctx: &Ctx, pos: BlockPos, dir: Direction) -> PlaceContext {
        let (sx, sy, sz) = dir.step();
        let loc =
            Vec3::new(pos.x as f64 + 0.5 + sx as f64 * 0.5, pos.y as f64 + 0.5 + sy as f64 * 0.5, pos.z as f64 + 0.5 + sz as f64 * 0.5);
        let hit = BlockHit { pos, face: dir, location: loc, inside: false };
        PlaceContext::new(ctx, self.player, self.main_hand, self.item.clone(), hit)
    }
    pub fn clicked_pos(&self) -> BlockPos {
        if self.replace_clicked { self.hit.pos } else { self.relative_pos }
    }
    pub fn clicked_face(&self) -> Direction {
        self.hit.face
    }
    pub fn click_location(&self) -> Vec3 {
        self.hit.location
    }
    /// vanilla canPlace
    pub fn can_place(&self, ctx: &Ctx) -> bool {
        if self.replace_clicked {
            return true;
        }
        let s = ctx.block_state(self.clicked_pos());
        behaviour(s.block()).can_be_replaced(s, self)
    }
    pub fn replacing_clicked_on_block(&self) -> bool {
        self.replace_clicked
    }
    /// vanilla getHorizontalDirection (player facing; NORTH without a player)
    pub fn horizontal_direction(&self) -> Direction {
        if self.player.is_none() {
            return Direction::North;
        }
        Direction::from_y_rot(self.y_rot as f64)
    }
    /// vanilla getRotation
    pub fn rotation(&self) -> f32 {
        self.y_rot
    }
    /// vanilla Direction.orderedByNearest(player)
    pub fn ordered_by_nearest(&self) -> [Direction; 6] {
        ordered_by_nearest(self.y_rot, self.x_rot)
    }
    /// vanilla getNearestLookingDirection
    pub fn nearest_looking_direction(&self) -> Direction {
        self.ordered_by_nearest()[0]
    }
    /// vanilla getNearestLookingDirections (clicked face's opposite first when not replacing)
    pub fn nearest_looking_directions(&self) -> [Direction; 6] {
        let mut d = self.ordered_by_nearest();
        if self.replace_clicked {
            return d;
        }
        let want = self.clicked_face().opposite();
        let mut index = 0;
        while index < d.len() && d[index] != want {
            index += 1;
        }
        if index > 0 && index < d.len() {
            d.copy_within(0..index, 1);
            d[0] = want;
        }
        d
    }
}

/// vanilla `Direction.orderedByNearest(entity)` from view rotations.
pub fn ordered_by_nearest(y_rot: f32, x_rot: f32) -> [Direction; 6] {
    use crate::physics::{mth_cos, mth_sin};
    let pitch = x_rot * 0.017453292f32;
    let yaw = -y_rot * 0.017453292f32;
    let (pitch_sin, pitch_cos) = (mth_sin(pitch as f64), mth_cos(pitch as f64));
    let (yaw_sin, yaw_cos) = (mth_sin(yaw as f64), mth_cos(yaw as f64));
    let x_pos = yaw_sin > 0.0;
    let y_pos = pitch_sin < 0.0;
    let z_pos = yaw_cos > 0.0;
    let x_yaw = if x_pos { yaw_sin } else { -yaw_sin };
    let y_mag = if y_pos { -pitch_sin } else { pitch_sin };
    let z_yaw = if z_pos { yaw_cos } else { -yaw_cos };
    let x_mag = x_yaw * pitch_cos;
    let z_mag = z_yaw * pitch_cos;
    let ax = if x_pos { Direction::East } else { Direction::West };
    let ay = if y_pos { Direction::Up } else { Direction::Down };
    let az = if z_pos { Direction::South } else { Direction::North };
    let arr = |a: Direction, b: Direction, c: Direction| [a, b, c, c.opposite(), b.opposite(), a.opposite()];
    if x_yaw > z_yaw {
        if y_mag > x_mag {
            return arr(ay, ax, az);
        }
        if z_mag > y_mag {
            return arr(ax, az, ay);
        }
        return arr(ax, ay, az);
    }
    if y_mag > z_mag {
        return arr(ay, az, ax);
    }
    if x_mag > y_mag {
        return arr(az, ax, ay);
    }
    arr(az, ay, ax)
}

/// The block a block item places (vanilla `BlockItem.getBlock`), `None` for other items.
pub fn item_block(s: &ItemStack) -> Option<Block> {
    if s.is_empty() {
        return None;
    }
    Item::from_id(s.item as u32).and_then(|it| it.block())
}

/// Wall variant of a `StandingAndWallBlockItem` (signs, torches, heads, banners, ...).
fn wall_block_of(item: i32) -> Option<(Block, Direction)> {
    let e = super::classes::WALL_BLOCK_ITEMS.iter().find(|e| e.0 as i32 == item)?;
    Some((Block(e.1), Direction::from_name(e.2)?))
}

/// The generic pre-framework placement heuristic (see module docs). Not vanilla.
pub fn legacy_placement_state(ctx: &Ctx, place: &PlaceContext, block: Block) -> Option<BlockState> {
    let face = place.clicked_face();
    let cursor_y = place.click_location().y - place.clicked_pos().y as f64;
    let mut s = block.default_state();
    let name = block.name();
    let has = |p: &str| block.properties().any(|d| d.name == p);
    if has("axis") {
        let axis = match face.axis() {
            crate::physics::Axis::Y => "y",
            crate::physics::Axis::Z => "z",
            crate::physics::Axis::X => "x",
        };
        s = s.with_prop("axis", axis);
    }
    if has("facing") {
        let six = block.properties().find(|d| d.name == "facing").is_some_and(|d| d.values.contains(&"up"));
        let look = place.nearest_looking_direction();
        let dir = if six {
            if name == "minecraft:observer" { look } else { look.opposite() }
        } else if name.ends_with("_stairs") || name.ends_with("_door") || name.ends_with("_fence_gate") || name.ends_with("_trapdoor") {
            place.horizontal_direction()
        } else {
            place.horizontal_direction().opposite()
        };
        s = s.with_prop("facing", dir.name());
    }
    let top = face == Direction::Down || (face != Direction::Up && cursor_y > 0.5);
    if has("half") && (name.ends_with("_stairs") || name.ends_with("_trapdoor")) {
        s = s.with_prop("half", if top { "top" } else { "bottom" });
    }
    if name.ends_with("_slab") {
        let existing = ctx.block_state(place.clicked_pos());
        if existing.block() == block {
            return Some(existing.with_prop("type", "double").with_bool("waterlogged", false));
        }
        s = s.with_prop("type", if top { "top" } else { "bottom" });
    }
    if has("waterlogged") {
        s = s.with_bool("waterlogged", super::behaviours::placement_waterlogged(ctx, place.clicked_pos()));
    }
    Some(s)
}

/// vanilla `Level.isUnobstructed(state, pos, placementContext)`: no building-blocking entity
/// (non-spectator players, falling blocks; see `blocks_building`) intersects the new shape.
pub fn is_unobstructed(ctx: &Ctx, state: BlockState, pos: BlockPos) -> bool {
    let shape = super::collision_shape(state, pos, &crate::physics::collide::CollisionContext::default());
    if shape.is_empty() {
        return true;
    }
    let Some(bounds) = shape.bounds() else { return true };
    for p in ctx.players.iter() {
        if p.level != ctx.li || p.removed || p.is_spectator() {
            continue;
        }
        let bb = p.bounding_box();
        if bb.intersects(&bounds) && shape.intersects(&bb) {
            return false;
        }
    }
    let mut blocked = false;
    ctx.level.entities.query(&bounds, |_, e| {
        if e.base.removed.is_none() && blocks_building(e) {
            let bb = e.base.bb();
            if bb.intersects(&bounds) && shape.intersects(&bb) {
                blocked = true;
                return false;
            }
        }
        true
    });
    !blocked
}

/// vanilla `Entity.blocksBuilding` for the entity types mcrs implements (living entities,
/// boats, minecarts, TNT, crystals and armor stands are agent A's to add).
fn blocks_building(e: &crate::entity::Entity) -> bool {
    e.base.kind == crate::entity::types::kind("minecraft:falling_block")
}

/// vanilla `BlockItem.getPlacementState` (+ `StandingAndWallBlockItem` override).
fn placement_state(ctx: &Ctx, place: &PlaceContext, block: Block) -> Option<BlockState> {
    if let Some((wall, attach)) = wall_block_of(place.item.item) {
        // vanilla StandingAndWallBlockItem.getPlacementState
        let wall_state = behaviour(wall).state_for_placement(ctx, place, wall);
        let pos = place.clicked_pos();
        let mut chosen = None;
        for d in place.nearest_looking_directions() {
            if d == attach.opposite() {
                continue;
            }
            let possible = if d == attach { behaviour(block).state_for_placement(ctx, place, block) } else { wall_state };
            if let Some(s) = possible
                && behaviour(s.block()).can_survive(s, ctx, pos)
            {
                chosen = Some(s);
                break;
            }
        }
        return chosen.filter(|s| is_unobstructed(ctx, *s, pos));
    }
    let s = behaviour(block).state_for_placement(ctx, place, block)?;
    let pos = place.clicked_pos();
    // vanilla canPlace: mustSurvive (true for BlockItem) && unobstructed
    (behaviour(s.block()).can_survive(s, ctx, pos) && is_unobstructed(ctx, s, pos)).then_some(s)
}

/// vanilla `BlockItem.useOn` → `place` for a block item. `player` places with `main_hand`.
pub fn place_block_item(ctx: &mut Ctx, place: PlaceContext) -> InteractionResult {
    let Some(block) = item_block(&place.item) else { return InteractionResult::Pass };
    if !place.can_place(ctx) {
        return InteractionResult::Fail;
    }
    let Some(state) = placement_state(ctx, &place, block) else { return InteractionResult::Fail };
    let pos = place.clicked_pos();
    // vanilla DoubleHighBlockItem.placeBlock: clear the space above first (flags 27)
    if registry::item_is_instance(place.item.item, "DoubleHighBlockItem") {
        let above = BlockPos::new(pos.x, pos.y + 1, pos.z);
        let water = ctx.block_state(above).fluid().kind == "minecraft:water";
        let s = if water { super::block("minecraft:water").default_state() } else { BlockState::AIR };
        ctx.set_block(above, s, 27);
    }
    // vanilla BlockItem.placeBlock: setBlock(pos, state, UPDATE_ALL_IMMEDIATE)
    if !ctx.set_block(pos, state, flags::UPDATE_ALL_IMMEDIATE) {
        return InteractionResult::Fail;
    }
    let mut placed = ctx.block_state(pos);
    if placed.block() == state.block() {
        placed = update_block_state_from_tag(ctx, pos, &place.item, placed);
        let updated = update_custom_block_entity_tag(ctx, pos, &place.item);
        apply_block_entity_components(ctx, pos, &place.item);
        behaviour(placed.block()).set_placed_by(ctx, pos, placed, place.player, &place.item);
        // vanilla SignItem.updateCustomBlockEntityTag: open the editor for the placer
        if !updated
            && registry::item_is_instance(place.item.item, "SignItem")
            && let Some(p) = place.player
        {
            super::behaviours::sign::open_text_edit(ctx, p, pos, true);
        }
        if let Some(p) = place.player {
            crate::advancement::triggers::placed_block(ctx, p, pos, &place.item);
        }
    }
    // vanilla: getPlaceSound(state) with the SoundType's volume/pitch, to everyone near but the
    // placer (SolidBucketItem: its own place sound)
    if let Some(&(sound, volume, pitch)) = super::classes::BLOCK_PLACE_SOUND.get(placed.block().0 as usize) {
        let sound =
            if registry::item_is_instance(place.item.item, "SolidBucketItem") { "minecraft:item.bucket.empty_powder_snow" } else { sound };
        ctx.play_block_sound(place.player, pos, sound, sound_source::BLOCKS, (volume + 1.0) / 2.0, pitch * 0.8);
    }
    ctx.game_event(super::game_event::BLOCK_PLACE, pos, place.player.map(super::game_event::EventSource::Player));
    // vanilla itemStack.consume(1, player)
    if let Some(p) = place.player
        && !ctx.players[p].has_infinite_materials()
    {
        let slot = if place.main_hand { ctx.players[p].selected_storage_slot() } else { crate::game::player::OFFHAND_SLOT };
        let it = &mut ctx.players[p].inventory[slot];
        if !it.is_empty() && it.item == place.item.item {
            it.shrink(1);
            if it.is_empty() {
                *it = ItemStack::EMPTY;
            }
        }
    }
    InteractionResult::Success
}

/// vanilla `BlockItem.updateBlockStateFromTag` (`minecraft:block_state` component).
fn update_block_state_from_tag(ctx: &mut Ctx, pos: BlockPos, item: &ItemStack, placed: BlockState) -> BlockState {
    let Some(mc_nbt::Tag::Compound(props)) = item.get("minecraft:block_state") else { return placed };
    let mut s = placed;
    for (k, v) in props.iter() {
        if let Some(v) = v.as_str()
            && let Some(n) = s.with(k, v)
        {
            s = n;
        }
    }
    if s != placed {
        ctx.set_block(pos, s, flags::UPDATE_CLIENTS);
    }
    s
}

/// vanilla `BlockItem.updateCustomBlockEntityTag` (`minecraft:block_entity_data`): not
/// implemented — op-only type checks and typed loading are agent B/C's. Returns `false`
/// (nothing applied) like vanilla when there is no data.
fn update_custom_block_entity_tag(_ctx: &mut Ctx, _pos: BlockPos, item: &ItemStack) -> bool {
    if item.get("minecraft:block_entity_data").is_some() {
        tracing::warn!("unimplemented: minecraft:block_entity_data on placed block items (ignored)");
    }
    false
}

/// vanilla `BlockEntity.applyComponentsFromItemStack` for the modelled block entities:
/// containers take `custom_name` and `container`; other components are kept on the item only.
fn apply_block_entity_components(ctx: &mut Ctx, pos: BlockPos, item: &ItemStack) {
    let name = item.get("minecraft:custom_name").cloned();
    let container = item.get("minecraft:container").cloned();
    let lock = item.get("minecraft:lock").cloned();
    let Some(be) = ctx.level.block_entity_mut(pos) else { return };
    if let Some(n) = name {
        be.raw.insert("CustomName".into(), n);
    }
    if let Some(l) = lock {
        be.raw.insert("lock".into(), l);
    }
    if let Some(mc_nbt::Tag::List(list)) = container
        && let Some(items) = be.logic.container()
    {
        // vanilla ItemContainerContents.copyInto: {slot, item} entries
        for c in list.as_compounds() {
            let slot = c.get("slot").and_then(|v| v.as_i32()).unwrap_or(-1);
            if slot >= 0
                && (slot as usize) < items.len()
                && let Some(mc_nbt::Tag::Compound(ic)) = c.get("item")
                && let Some(s) = ItemStack::from_nbt(ic)
            {
                items[slot as usize] = s;
            }
        }
    }
    ctx.level.mark_dirty(mc_world::ChunkPos::new(pos.x >> 4, pos.z >> 4));
}

/// AABB helper for block-space tests.
pub fn block_aabb(pos: BlockPos) -> Aabb {
    Aabb::new(pos.x as f64, pos.y as f64, pos.z as f64, pos.x as f64 + 1.0, pos.y as f64 + 1.0, pos.z as f64 + 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_directions() {
        // looking straight down
        assert_eq!(ordered_by_nearest(0.0, 90.0)[0], Direction::Down);
        // facing south (yaw 0), level
        assert_eq!(ordered_by_nearest(0.0, 0.0)[0], Direction::South);
        assert_eq!(ordered_by_nearest(90.0, 10.0)[0], Direction::West);
        assert_eq!(ordered_by_nearest(-90.0, -10.0)[0], Direction::East);
        let d = ordered_by_nearest(180.0, -60.0);
        assert_eq!(d[0], Direction::Up);
        assert_eq!(d[5], Direction::Down);
    }
}
