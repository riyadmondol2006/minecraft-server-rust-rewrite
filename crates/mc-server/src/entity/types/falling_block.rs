//! vanilla `FallingBlockEntity` (+ `FallingBlockEntity.fall`). Concrete powder hardening,
//! anvil damage and `Fallable.onLand` hooks are follow-ups (agent B); landing, dropping as an
//! item and the 600-tick timeout are vanilla.
//!
//! OWNERSHIP: agent A (entities / mob AI / physics / combat).

use std::any::Any;

use mc_data::BlockState;
use mc_nbt::{Compound, Tag};
use mc_protocol::types::{BlockPos, Vec3};

use crate::block::{StateExt, behaviour};
use crate::entity::data::base::FIRST_SUBCLASS;
use crate::entity::{DataValue, Entity, EntityBase, EntityLogic, SynchedData, apply_gravity, motion};
use crate::game::ctx::Ctx;
use crate::physics::vec;

pub const DATA_START_POS: u8 = FIRST_SUBCLASS;

pub struct FallingBlockEntity {
    pub block_state: BlockState,
    pub time: i32,
    pub drop_item: bool,
    pub cancel_drop: bool,
    pub hurt_entities: bool,
    pub fall_damage_max: i32,
    pub fall_damage_per_distance: f32,
    pub block_data: Option<Compound>,
}

impl Default for FallingBlockEntity {
    fn default() -> Self {
        FallingBlockEntity {
            block_state: BlockState::parse("minecraft:sand").unwrap_or(BlockState::AIR),
            time: 0,
            drop_item: true,
            cancel_drop: false,
            hurt_entities: false,
            fall_damage_max: 40,
            fall_damage_per_distance: 0.0,
            block_data: None,
        }
    }
}

/// vanilla `FallingBlockEntity.fall(level, pos, state)`: replace the block with its fluid and
/// spawn the entity at the block's bottom centre.
pub fn fall(ctx: &mut Ctx, pos: BlockPos, state: BlockState) -> bool {
    let falling_state = if state.has_prop("waterlogged") { state.with_bool("waterlogged", false) } else { state };
    let kind = crate::entity::types::kind("minecraft:falling_block");
    let logic = FallingBlockEntity { block_state: falling_state, ..Default::default() };
    let p = Vec3::new(pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5);
    let mut e = Entity::new(kind, ctx.ids.allocate(), p, Box::new(logic));
    e.base.data.set(DATA_START_POS, DataValue::BlockPos(e.base.block_position()));
    let fluid = crate::block::behaviours::legacy_fluid_block(state);
    ctx.set_block_and_update(pos, fluid);
    ctx.add_fresh_entity(e).is_some()
}

impl FallingBlockEntity {
    fn spawn_at_location(&self, e: &EntityBase, ctx: &mut Ctx) {
        // vanilla spawnAtLocation(level, block) → ItemEntity at y + 0 with default delay
        let item = crate::block::registry::block_item(self.block_state.block());
        if item != 0 && ctx.rule_bool("minecraft:entity_drops") {
            let stack = crate::item::ItemStack::new(item, 1);
            let mut it = crate::entity::types::item::new_item_entity(ctx, e.pos, stack);
            if let Some(l) = it.logic_as_mut::<crate::entity::types::item::ItemEntity>() {
                l.pickup_delay = 10;
            }
            ctx.add_fresh_entity(it);
        }
    }
}

impl EntityLogic for FallingBlockEntity {
    fn define_data(&self, data: &mut SynchedData) {
        data.define(DATA_START_POS, DataValue::BlockPos(BlockPos::new(0, 0, 0)));
    }
    fn default_gravity(&self) -> f64 {
        0.04
    }
    fn spawn_data(&self, _e: &EntityBase) -> i32 {
        // vanilla getAddEntityPacket: Block.getId(blockState)
        self.block_state.0 as i32
    }
    fn tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        if self.block_state.is_air() {
            e.discard();
            return;
        }
        self.time += 1;
        apply_gravity(e, self.default_gravity());
        let d = e.delta;
        motion::move_self(e, self, ctx, d, 0.500001);
        if e.is_alive() {
            let pos = e.block_position();
            if e.on_ground {
                let current = ctx.block_state(pos);
                e.delta = vec::mul(e.delta, 0.7, -0.5, 0.7);
                if current.block() != crate::block::block("minecraft:moving_piston") {
                    if !self.cancel_drop {
                        // vanilla: canBeReplaced(DirectionalPlaceContext(DOWN, EMPTY, UP)) — the
                        // generic replaceability of the target (no item)
                        let may_replace = current.is_replaceable();
                        let below = ctx.block_state(BlockPos::new(pos.x, pos.y - 1, pos.z));
                        let would_continue = crate::block::behaviours::gravity::is_free(below);
                        let would_survive = behaviour(self.block_state.block()).can_survive(self.block_state, ctx, pos) && !would_continue;
                        if may_replace && would_survive {
                            let mut s = self.block_state;
                            if s.has_prop("waterlogged") && current.fluid().kind == "minecraft:water" {
                                s = s.with_bool("waterlogged", true);
                            }
                            if ctx.set_block_and_update(pos, s) {
                                let now = ctx.block_state(pos);
                                e.tracked.broadcast(&mc_protocol::packets::play::BlockUpdate { pos, state: now.0 as i32 });
                                e.tracked.broadcast(&mc_protocol::packets::play::AddTransientBlock { pos, state: now.0 as i32 });
                                e.discard();
                                // vanilla Fallable.onLand(level, pos, blockState, replaced, this)
                                crate::block::behaviours::gravity::on_land(ctx, pos, s, current);
                                if let Some(bd) = &self.block_data {
                                    crate::block_entity::merge_falling_data(ctx, pos, bd);
                                }
                            } else if self.drop_item {
                                e.discard();
                                self.spawn_at_location(e, ctx);
                            }
                        } else {
                            e.discard();
                            if self.drop_item {
                                self.spawn_at_location(e, ctx);
                            }
                        }
                    } else {
                        e.discard();
                    }
                }
            } else if (self.time > 100 && (pos.y <= ctx.level.dim.min_y || pos.y > ctx.level.max_y())) || self.time > 600 {
                if self.drop_item {
                    self.spawn_at_location(e, ctx);
                }
                e.discard();
            }
        }
        e.delta = vec::scale(e.delta, self.air_drag() as f64);
        e.requires_precise_position = e.horizontal_collision || e.vertical_collision;
    }
    fn save(&self, _e: &EntityBase, out: &mut Compound) {
        out.insert("BlockState".into(), Tag::Compound(crate::block_entity::state_to_nbt(self.block_state)));
        out.insert("Time".into(), Tag::Int(self.time));
        out.insert("DropItem".into(), Tag::Byte(self.drop_item as i8));
        out.insert("HurtEntities".into(), Tag::Byte(self.hurt_entities as i8));
        out.insert("FallHurtAmount".into(), Tag::Float(self.fall_damage_per_distance));
        out.insert("FallHurtMax".into(), Tag::Int(self.fall_damage_max));
        if let Some(bd) = &self.block_data {
            out.insert("TileEntityData".into(), Tag::Compound(bd.clone()));
        }
        if self.cancel_drop {
            out.insert("CancelDrop".into(), Tag::Byte(1));
        }
    }
    fn load(&mut self, _e: &mut EntityBase, nbt: &Compound) {
        if let Some(s) = nbt.get("BlockState").and_then(|v| v.as_compound()).and_then(crate::block_entity::state_from_nbt) {
            self.block_state = s;
        }
        self.time = nbt.get("Time").and_then(|v| v.as_i32()).unwrap_or(0);
        self.drop_item = nbt.get("DropItem").and_then(|v| v.as_bool()).unwrap_or(true);
        self.hurt_entities = nbt.get("HurtEntities").and_then(|v| v.as_bool()).unwrap_or(false);
        self.fall_damage_per_distance = nbt.get("FallHurtAmount").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
        self.fall_damage_max = nbt.get("FallHurtMax").and_then(|v| v.as_i32()).unwrap_or(40);
        self.block_data = nbt.get("TileEntityData").and_then(|v| v.as_compound()).cloned();
        self.cancel_drop = nbt.get("CancelDrop").and_then(|v| v.as_bool()).unwrap_or(false);
    }
    fn owned_keys(&self) -> &'static [&'static str] {
        &["BlockState", "Time", "DropItem", "HurtEntities", "FallHurtAmount", "FallHurtMax", "TileEntityData", "CancelDrop"]
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}
