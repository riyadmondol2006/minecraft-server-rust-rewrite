//! vanilla `VehicleEntity` + `AbstractMinecart` + `OldMinecartBehavior` + `Minecart`
//! (`net.minecraft.world.entity.vehicle`): rail following (straight, curves, slopes), powered /
//! unpowered powered rails, activator rails, off-rail movement, water slowdown, minecart-minecart
//! pushing, picking up mobs, damage and breaking. The 26.3 default (non-experimental) behaviour;
//! `minecart_improvements` is an experimental feature flag (not enabled).
//!
//! OWNERSHIP: agent A2.

use mc_data::BlockState;
use mc_nbt::{Compound, Tag};
use mc_protocol::types::{BlockPos, Vec3};

use crate::entity::damage::DamageSource;
use crate::entity::{DataValue, EntityBase, EntityLogic, SynchedData, motion};
use crate::game::ctx::Ctx;
use crate::physics::floor;

/// VehicleEntity + AbstractMinecart synched data
pub mod data {
    pub const HURT: u8 = 8;
    pub const HURT_DIR: u8 = 9;
    pub const DAMAGE: u8 = 10;
    pub const DISPLAY_BLOCK: u8 = 11;
    pub const DISPLAY_OFFSET: u8 = 12;
}

pub const KEYS: &[&str] = &["DisplayState", "DisplayOffset", "FlippedRotation", "HasTicked"];

/// vanilla OldMinecartBehavior constants
const RIDABLE_THRESHOLD: f64 = 0.01;

/// The rail exits of a shape (vanilla AbstractMinecart.EXITS): two (dx, dy, dz) offsets.
pub fn exits(shape: &str) -> Option<([i32; 3], [i32; 3])> {
    let (w, e, n, s) = ([-1, 0, 0], [1, 0, 0], [0, 0, -1], [0, 0, 1]);
    let below = |v: [i32; 3]| [v[0], v[1] - 1, v[2]];
    Some(match shape {
        "north_south" => (n, s),
        "east_west" => (w, e),
        "ascending_east" => (below(w), e),
        "ascending_west" => (w, below(e)),
        "ascending_north" => (n, below(s)),
        "ascending_south" => (below(n), s),
        "south_east" => (s, e),
        "south_west" => (s, w),
        "north_west" => (n, w),
        "north_east" => (n, e),
        _ => return None,
    })
}

/// vanilla BaseRailBlock.isRail(state): `#rails` (all rails are BaseRailBlocks)
pub fn is_rail(s: BlockState) -> bool {
    crate::block::tags::state_has(s, "minecraft:rails")
}

fn shape_of(s: BlockState) -> &'static str {
    s.get("shape").unwrap_or("north_south")
}

fn h_len(v: Vec3) -> f64 {
    (v.x * v.x + v.z * v.z).sqrt()
}

pub struct Minecart {
    pub on_rails: bool,
    pub flipped: bool,
    /// vanilla wasTouchingWater (updateFluidInteraction after the behaviour tick)
    pub in_water: bool,
    pub in_lava: bool,
    /// vanilla yRotO (setOldPosAndRot before the tick)
    y_rot_o: f32,
}

impl Default for Minecart {
    fn default() -> Self {
        Minecart { on_rails: false, flipped: false, in_water: false, in_lava: false, y_rot_o: 0.0 }
    }
}

impl Minecart {
    fn hurt_time(e: &EntityBase) -> i32 {
        e.data.int(data::HURT)
    }
    fn damage(e: &EntityBase) -> f32 {
        match e.data.get(data::DAMAGE) {
            Some(DataValue::Float(f)) => *f,
            _ => 0.0,
        }
    }
    fn set_damage(e: &mut EntityBase, v: f32) {
        e.data.set(data::DAMAGE, DataValue::Float(v));
    }
    fn is_vehicle(e: &EntityBase) -> bool {
        !e.passengers.is_empty()
    }
    /// vanilla getCurrentBlockPosOrRailBelow (old behaviour)
    pub fn current_block_pos_or_rail_below(e: &EntityBase, ctx: &Ctx) -> BlockPos {
        let (xt, mut yt, zt) = (floor(e.pos.x), floor(e.pos.y), floor(e.pos.z));
        if is_rail(ctx.block_state(BlockPos::new(xt, yt - 1, zt))) {
            yt -= 1;
        }
        BlockPos::new(xt, yt, zt)
    }
    fn max_speed(&self) -> f64 {
        if self.in_water { 0.2 } else { 0.4 }
    }
    fn slowdown_factor(e: &EntityBase) -> f64 {
        if Self::is_vehicle(e) { 0.997 } else { 0.96 }
    }
    /// vanilla applyNaturalSlowdown
    fn apply_natural_slowdown(&self, e: &EntityBase, m: Vec3) -> Vec3 {
        let f = Self::slowdown_factor(e);
        let mut v = Vec3::new(m.x * f, 0.0, m.z * f);
        if self.in_water {
            v = Vec3::new(v.x * 0.949999988079071, v.y * 0.949999988079071, v.z * 0.949999988079071);
        }
        v
    }
    fn is_redstone_conductor(ctx: &Ctx, pos: BlockPos) -> bool {
        ctx.block_state(pos).physical().redstone_conductor
    }
    /// vanilla AbstractMinecart.move(SELF, delta) (old behaviour: + applyEffectsFromBlocks at the
    /// current position)
    fn move_self(&mut self, e: &mut EntityBase, ctx: &mut Ctx, delta: Vec3) {
        motion::move_self(e, self, ctx, delta, 0.2);
        self.apply_effects_from_blocks(e, ctx);
    }
    /// vanilla applyEffectsFromBlocks(position, position) (old behaviour): blocks inside the box
    fn apply_effects_from_blocks(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        let p = e.pos;
        crate::entity::living::travel::check_inside_blocks(e, self, ctx, p, p);
    }
    /// vanilla OldMinecartBehavior.getPos(x, y, z)
    fn get_pos(ctx: &Ctx, x: f64, y: f64, z: f64) -> Option<Vec3> {
        let (xt, mut yt, zt) = (floor(x), floor(y), floor(z));
        if is_rail(ctx.block_state(BlockPos::new(xt, yt - 1, zt))) {
            yt -= 1;
        }
        let state = ctx.block_state(BlockPos::new(xt, yt, zt));
        if !is_rail(state) {
            return None;
        }
        let (e0, e1) = exits(shape_of(state))?;
        let x0 = xt as f64 + 0.5 + e0[0] as f64 * 0.5;
        let y0 = yt as f64 + 0.0625 + e0[1] as f64 * 0.5;
        let z0 = zt as f64 + 0.5 + e0[2] as f64 * 0.5;
        let x1 = xt as f64 + 0.5 + e1[0] as f64 * 0.5;
        let y1 = yt as f64 + 0.0625 + e1[1] as f64 * 0.5;
        let z1 = zt as f64 + 0.5 + e1[2] as f64 * 0.5;
        let xd = x1 - x0;
        let yd = (y1 - y0) * 2.0;
        let zd = z1 - z0;
        let progress = if xd == 0.0 {
            z - zt as f64
        } else if zd == 0.0 {
            x - xt as f64
        } else {
            ((x - x0) * xd + (z - z0) * zd) * 2.0
        };
        let mut y2 = y0 + yd * progress;
        if yd < 0.0 {
            y2 += 1.0;
        } else if yd > 0.0 {
            y2 += 0.5;
        }
        Some(Vec3::new(x0 + xd * progress, y2, z0 + zd * progress))
    }
    /// vanilla AbstractMinecart.comeOffTrack
    fn come_off_track(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        let max = self.max_speed();
        let m = e.delta;
        e.delta = Vec3::new(m.x.clamp(-max, max), m.y, m.z.clamp(-max, max));
        if e.on_ground {
            e.delta = Vec3::new(e.delta.x * 0.5, e.delta.y * 0.5, e.delta.z * 0.5);
        }
        let d = e.delta;
        self.move_self(e, ctx, d);
        if !e.on_ground {
            // vanilla getAirDrag = WATER_SLOWDOWN_FACTOR (0.95f)
            let f = 0.95f32 as f64;
            e.delta = Vec3::new(e.delta.x * f, e.delta.y * f, e.delta.z * f);
        }
    }
    /// vanilla OldMinecartBehavior.moveAlongTrack
    fn move_along_track(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        let pos = Self::current_block_pos_or_rail_below(e, ctx);
        let state = ctx.block_state(pos);
        motion::reset_fall_distance(e);
        let (x, y, z) = (e.pos.x, e.pos.y, e.pos.z);
        let old_pos = Self::get_pos(ctx, x, y, z);
        let mut y2 = pos.y as f64;
        let mut power_track = false;
        let mut halt_track = false;
        if state.block().name() == "minecraft:powered_rail" {
            power_track = state.get("powered") == Some("true");
            halt_track = !power_track;
        }
        let mut slide = 0.0078125;
        if self.in_water {
            slide *= 0.2;
        }
        let shape = shape_of(state);
        let m = e.delta;
        match shape {
            "ascending_east" => {
                e.delta = Vec3::new(m.x - slide, m.y, m.z);
                y2 += 1.0;
            }
            "ascending_west" => {
                e.delta = Vec3::new(m.x + slide, m.y, m.z);
                y2 += 1.0;
            }
            "ascending_north" => {
                e.delta = Vec3::new(m.x, m.y, m.z + slide);
                y2 += 1.0;
            }
            "ascending_south" => {
                e.delta = Vec3::new(m.x, m.y, m.z - slide);
                y2 += 1.0;
            }
            _ => {}
        }
        let Some((e0, e1)) = exits(shape) else { return };
        let m2 = e.delta;
        let (mut xd, mut zd) = ((e1[0] - e0[0]) as f64, (e1[2] - e0[2]) as f64);
        let length = (xd * xd + zd * zd).sqrt();
        if m2.x * xd + m2.z * zd < 0.0 {
            xd = -xd;
            zd = -zd;
        }
        let pow = 2.0f64.min(h_len(m2));
        e.delta = Vec3::new(pow * xd / length, m2.y, pow * zd / length);
        // a riding player's move intent (vanilla getLastClientMoveIntent)
        if let Some(intent) = crate::entity::riding::player_move_intent(ctx, e)
            && intent.x * intent.x + intent.y * intent.y + intent.z * intent.z > 0.0
        {
            let own = e.delta.x * e.delta.x + e.delta.z * e.delta.z;
            if own < RIDABLE_THRESHOLD {
                e.delta = Vec3::new(e.delta.x + intent.x * 0.001, e.delta.y, e.delta.z + intent.z * 0.001);
                halt_track = false;
            }
        }
        if halt_track {
            if h_len(e.delta) < 0.03 {
                e.delta = Vec3::ZERO;
            } else {
                e.delta = Vec3::new(e.delta.x * 0.5, 0.0, e.delta.z * 0.5);
            }
        }
        let x0 = pos.x as f64 + 0.5 + e0[0] as f64 * 0.5;
        let z0 = pos.z as f64 + 0.5 + e0[2] as f64 * 0.5;
        let x1 = pos.x as f64 + 0.5 + e1[0] as f64 * 0.5;
        let z1 = pos.z as f64 + 0.5 + e1[2] as f64 * 0.5;
        let (xd2, zd2) = (x1 - x0, z1 - z0);
        let progress = if xd2 == 0.0 {
            z - pos.z as f64
        } else if zd2 == 0.0 {
            x - pos.x as f64
        } else {
            ((x - x0) * xd2 + (z - z0) * zd2) * 2.0
        };
        e.pos = Vec3::new(x0 + xd2 * progress, y2, z0 + zd2 * progress);
        let scale = if Self::is_vehicle(e) { 0.75 } else { 1.0 };
        let max = self.max_speed();
        let m3 = e.delta;
        self.move_self(e, ctx, Vec3::new((scale * m3.x).clamp(-max, max), 0.0, (scale * m3.z).clamp(-max, max)));
        let (fx, fz) = (floor(e.pos.x) - pos.x, floor(e.pos.z) - pos.z);
        if e0[1] != 0 && fx == e0[0] && fz == e0[2] {
            e.pos.y += e0[1] as f64;
        } else if e1[1] != 0 && fx == e1[0] && fz == e1[2] {
            e.pos.y += e1[1] as f64;
        }
        e.delta = self.apply_natural_slowdown(e, e.delta);
        let new_pos = Self::get_pos(ctx, e.pos.x, e.pos.y, e.pos.z);
        if let (Some(np), Some(op)) = (new_pos, old_pos) {
            let speed = (op.y - np.y) * 0.05;
            let v = e.delta;
            let other = h_len(v);
            if other > 0.0 {
                e.delta = Vec3::new(v.x * ((other + speed) / other), v.y, v.z * ((other + speed) / other));
            }
            e.pos.y = np.y;
        }
        let (xn, zn) = (floor(e.pos.x), floor(e.pos.z));
        if xn != pos.x || zn != pos.z {
            let v = e.delta;
            let other = h_len(v);
            e.delta = Vec3::new(other * (xn - pos.x) as f64, v.y, other * (zn - pos.z) as f64);
        }
        if power_track {
            let v = e.delta;
            let sl = h_len(v);
            if sl > RIDABLE_THRESHOLD {
                e.delta = Vec3::new(v.x + v.x / sl * 0.06, v.y, v.z + v.z / sl * 0.06);
                return;
            }
            let (mut dx, mut dz) = (v.x, v.z);
            match shape {
                "east_west" => {
                    if Self::is_redstone_conductor(ctx, BlockPos::new(pos.x - 1, pos.y, pos.z)) {
                        dx = 0.02;
                    } else if Self::is_redstone_conductor(ctx, BlockPos::new(pos.x + 1, pos.y, pos.z)) {
                        dx = -0.02;
                    }
                }
                "north_south" => {
                    if Self::is_redstone_conductor(ctx, BlockPos::new(pos.x, pos.y, pos.z - 1)) {
                        dz = 0.02;
                    } else if Self::is_redstone_conductor(ctx, BlockPos::new(pos.x, pos.y, pos.z + 1)) {
                        dz = -0.02;
                    }
                }
                _ => return,
            }
            e.delta = Vec3::new(dx, v.y, dz);
        }
    }
    /// vanilla OldMinecartBehavior.pushAndPickupEntities
    fn push_and_pickup_entities(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        let hitbox = e.bb().inflate(0.20000000298023224, 0.0, 0.20000000298023224);
        let me = e.id;
        let mut hs = Vec::new();
        ctx.level.entities.query(&hitbox, |h, o| {
            if o.base.id != me && o.base.bb().intersects(&hitbox) && o.base.removed.is_none() {
                hs.push(h);
            }
            hs.len() < 256
        });
        let minecart_kinds = [
            "minecraft:minecart",
            "minecraft:chest_minecart",
            "minecraft:furnace_minecart",
            "minecraft:hopper_minecart",
            "minecraft:tnt_minecart",
            "minecraft:spawner_minecart",
            "minecraft:command_block_minecart",
        ];
        let is_cart = |k: mc_data::EntityKind| minecart_kinds.iter().any(|n| crate::entity::types::kind(n) == k);
        if e.delta.x * e.delta.x + e.delta.z * e.delta.z >= RIDABLE_THRESHOLD {
            // rideable: pushable entities are pushed, or picked up as passengers
            for h in hs {
                let Some(mut o) = ctx.level.entities.take(h) else { continue };
                if o.logic.is_pushable(&o.base) && o.base.removed.is_none() {
                    let golem = o.base.kind == crate::entity::types::kind("minecraft:iron_golem");
                    if golem || is_cart(o.base.kind) || Self::is_vehicle(e) || o.base.vehicle.is_some() || o.base.living.is_none() {
                        entity_push_from(&mut o.base, e);
                    } else {
                        crate::entity::riding::start_riding(ctx, &mut o.base, e);
                    }
                }
                ctx.level.entities.put_back(h, o);
            }
            // players are pushed (vanilla Player is in the list; pushing is client-side for
            // players, the server only moves the cart)
            for i in ctx.level_players().collect::<Vec<_>>() {
                let pb = ctx.players[i].bounding_box();
                if pb.intersects(&hitbox) && !ctx.players[i].is_spectator() && crate::entity::riding::player_vehicle(ctx, i) != Some(me) {
                    let ppos = ctx.players[i].pos;
                    self.push_by_pos(e, ppos, false);
                }
            }
            return;
        }
        for h in hs {
            let Some(mut o) = ctx.level.entities.take(h) else { continue };
            if !e.passengers.contains(&o.base.id) && is_cart(o.base.kind) {
                // entity.push(minecart): the other cart's AbstractMinecart.push(this)
                if let Some(other) = o.logic.as_any_mut().downcast_mut::<Minecart>() {
                    other.push_minecart(&mut o.base, e);
                }
            }
            ctx.level.entities.put_back(h, o);
        }
    }
    /// vanilla AbstractMinecart.push(entity) for another minecart `other` pushing this one
    pub fn push_minecart(&mut self, e: &mut EntityBase, other: &mut EntityBase) {
        if e.no_physics || other.no_physics || e.passengers.contains(&other.id) {
            return;
        }
        let (xa, za) = (other.pos.x - e.pos.x, other.pos.z - e.pos.z);
        let dd = xa * xa + za * za;
        if dd < 9.999999747378752E-5 {
            return;
        }
        let dd2 = dd.sqrt();
        let mut pow = 1.0 / dd2;
        if pow > 1.0 {
            pow = 1.0;
        }
        let xa5 = xa / dd2 * pow * 0.10000000149011612 * 0.5;
        let za5 = za / dd2 * pow * 0.10000000149011612 * 0.5;
        // vanilla pushOtherMinecart (old behaviour: only when moving along the cart's facing)
        let (xo, zo) = (other.pos.x - e.pos.x, other.pos.z - e.pos.z);
        let dl = (xo * xo + zo * zo).sqrt();
        let dir = if dl < 1.0E-5 { Vec3::ZERO } else { Vec3::new(xo / dl, 0.0, zo / dl) };
        let yr = e.y_rot * 0.017453292;
        let (fc, fs) = (crate::physics::mth_cos(yr as f64) as f64, crate::physics::mth_sin(yr as f64) as f64);
        let fl = (fc * fc + fs * fs).sqrt();
        let facing = if fl < 1.0E-5 { Vec3::ZERO } else { Vec3::new(fc / fl, 0.0, fs / fl) };
        let dot = (dir.x * facing.x + dir.z * facing.z).abs();
        if dot < 0.800000011920929 {
            return;
        }
        let m = e.delta;
        let om = other.delta;
        let xdd = (om.x + m.x) / 2.0;
        let zdd = (om.z + m.z) / 2.0;
        e.delta = Vec3::new(m.x * 0.2, m.y, m.z * 0.2);
        e.delta = Vec3::new(e.delta.x + xdd - xa5, e.delta.y, e.delta.z + zdd - za5);
        e.needs_sync = true;
        other.delta = Vec3::new(om.x * 0.2, om.y, om.z * 0.2);
        other.delta = Vec3::new(other.delta.x + xdd + xa5, other.delta.y, other.delta.z + zdd + za5);
        other.needs_sync = true;
    }
    /// vanilla AbstractMinecart.push(entity) for a non-minecart pusher at `p`
    fn push_by_pos(&mut self, e: &mut EntityBase, p: Vec3, _cart: bool) {
        let (xa, za) = (p.x - e.pos.x, p.z - e.pos.z);
        let dd = xa * xa + za * za;
        if dd < 9.999999747378752E-5 {
            return;
        }
        let dd2 = dd.sqrt();
        let mut pow = 1.0 / dd2;
        if pow > 1.0 {
            pow = 1.0;
        }
        let xa5 = xa / dd2 * pow * 0.10000000149011612 * 0.5;
        let za5 = za / dd2 * pow * 0.10000000149011612 * 0.5;
        e.delta = Vec3::new(e.delta.x - xa5, e.delta.y, e.delta.z - za5);
        e.needs_sync = true;
    }
    /// vanilla VehicleEntity.destroy: kill + the minecart item (entity_drops)
    fn destroy(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        crate::entity::riding::eject_passengers(ctx, e);
        e.discard();
        if !ctx.rule_bool("minecraft:entity_drops") {
            return;
        }
        if let Some(mut s) = crate::item::ItemStack::of("minecraft:minecart", 1) {
            if let Some(DataValue::OptComponent(Some(name))) = e.data.get(crate::entity::data::base::CUSTOM_NAME) {
                s.set_component("minecraft:custom_name", name.to_nbt());
            }
            let pos = e.pos;
            let mut item = crate::entity::types::item::new_item_entity(ctx, pos, s);
            if let Some(it) = item.logic_as_mut::<crate::entity::types::item::ItemEntity>() {
                it.pickup_delay = 10;
            }
            ctx.add_fresh_entity(item);
        }
    }
}

/// vanilla Entity.push(entity) for a pushed (non-minecart) entity: `pushed.push(cart)`
fn entity_push_from(pushed: &mut EntityBase, cart: &mut EntityBase) {
    crate::entity::living::travel::push_pair(cart, pushed);
}

impl EntityLogic for Minecart {
    fn define_data(&self, d: &mut SynchedData) {
        d.define(data::HURT, DataValue::Int(0));
        d.define(data::HURT_DIR, DataValue::Int(1));
        d.define(data::DAMAGE, DataValue::Float(0.0));
        d.define(data::DISPLAY_BLOCK, DataValue::OptBlockState(None));
        d.define(data::DISPLAY_OFFSET, DataValue::Int(6));
    }
    /// vanilla AbstractMinecart.tick (no Entity.baseTick)
    fn tick(&mut self, e: &mut EntityBase, ctx: &mut Ctx) {
        self.y_rot_o = e.y_rot;
        let ht = Self::hurt_time(e);
        if ht > 0 {
            e.data.set(data::HURT, DataValue::Int(ht - 1));
        }
        let dmg = Self::damage(e);
        if dmg > 0.0 {
            Self::set_damage(e, dmg - 1.0);
        }
        // checkBelowWorld
        if e.pos.y < (ctx.level.dim.min_y - 64) as f64 {
            e.discard();
            return;
        }
        // ---- OldMinecartBehavior.tick (server)
        let g = if self.in_water { 0.005 } else { 0.04 };
        crate::entity::apply_gravity(e, g);
        let pos = Self::current_block_pos_or_rail_below(e, ctx);
        let state = ctx.block_state(pos);
        self.on_rails = is_rail(state);
        if self.on_rails {
            self.move_along_track(e, ctx);
            if state.block().name() == "minecraft:activator_rail" {
                let powered = state.get("powered") == Some("true");
                self.activate(e, ctx, powered);
            }
        } else {
            self.come_off_track(e, ctx);
        }
        self.apply_effects_from_blocks(e, ctx);
        e.x_rot = 0.0;
        let (xd, zd) = (e.old_pos.x - e.pos.x, e.old_pos.z - e.pos.z);
        if xd * xd + zd * zd > 0.001 {
            e.y_rot = (crate::physics::mth_atan2(zd, xd) * 180.0 / std::f64::consts::PI) as f32;
            if self.flipped {
                e.y_rot += 180.0;
            }
        }
        let rd = crate::physics::wrap_degrees(e.y_rot - self.y_rot_o) as f64;
        if !(-170.0..170.0).contains(&rd) {
            e.y_rot += 180.0;
            self.flipped = !self.flipped;
        }
        e.x_rot %= 360.0;
        e.y_rot %= 360.0;
        self.push_and_pickup_entities(e, ctx);
        // ---- updateFluidInteraction, lava
        self.in_water = motion::fluid_height(e, ctx, true) > 0.0;
        self.in_lava = motion::fluid_height(e, ctx, false) > 0.0;
        if self.in_lava {
            if !e.kind.properties().fire_immune {
                e.remaining_fire_ticks = e.remaining_fire_ticks.max(300);
            }
            crate::entity::living::tick::lava_hurt(e, self, ctx);
            e.fall_distance *= 0.5;
        }
        e.first_tick = false;
        e.needs_sync = true;
    }
    fn save(&self, e: &EntityBase, out: &mut Compound) {
        if let Some(DataValue::OptBlockState(Some(s))) = e.data.get(data::DISPLAY_BLOCK) {
            out.insert("DisplayState".into(), crate::entity::persist::block_state_tag(*s));
        }
        let off = e.data.int(data::DISPLAY_OFFSET);
        if off != 6 {
            out.insert("DisplayOffset".into(), Tag::Int(off));
        }
        out.insert("FlippedRotation".into(), Tag::Byte(self.flipped as i8));
        out.insert("HasTicked".into(), Tag::Byte(e.first_tick as i8));
    }
    fn load(&mut self, e: &mut EntityBase, c: &Compound) {
        let disp = c.get("DisplayState").and_then(crate::entity::persist::block_state_from_tag);
        e.data.set(data::DISPLAY_BLOCK, DataValue::OptBlockState(disp));
        e.data.set(data::DISPLAY_OFFSET, DataValue::Int(c.get("DisplayOffset").and_then(|v| v.as_i32()).unwrap_or(6)));
        self.flipped = c.get("FlippedRotation").and_then(|v| v.as_bool()).unwrap_or(false);
        e.first_tick = c.get("HasTicked").and_then(|v| v.as_bool()).unwrap_or(false);
    }
    fn owned_keys(&self) -> &'static [&'static str] {
        KEYS
    }
    fn default_gravity(&self) -> f64 {
        if self.in_water { 0.005 } else { 0.04 }
    }
    fn air_drag(&self) -> f32 {
        0.95
    }
    /// vanilla VehicleEntity.hurtServer
    fn hurt(&mut self, e: &mut EntityBase, ctx: &mut Ctx, src: &DamageSource, amount: f32) -> bool {
        if e.removed.is_some() {
            return true;
        }
        if crate::entity::living::hurt::is_invulnerable_to_base(e, src) {
            return false;
        }
        let dir = e.data.int(data::HURT_DIR);
        e.data.set(data::HURT_DIR, DataValue::Int(-dir));
        e.data.set(data::HURT, DataValue::Int(10));
        e.sync_velocity = true;
        Self::set_damage(e, Self::damage(e) + amount * 10.0);
        let creative = src
            .causing
            .as_ref()
            .filter(|c| c.is_player)
            .and_then(|c| ctx.players.iter().find(|p| p.entity_id == c.id))
            .is_some_and(|p| p.abilities.instabuild);
        if !creative && Self::damage(e) > 40.0 {
            self.destroy(e, ctx);
            return true;
        }
        if creative {
            crate::entity::riding::eject_passengers(ctx, e);
            e.discard();
        }
        true
    }
    fn is_attackable(&self) -> bool {
        true
    }
    fn is_pickable(&self, e: &EntityBase) -> bool {
        e.removed.is_none()
    }
    fn is_pushable(&self, _e: &EntityBase) -> bool {
        true
    }
    /// vanilla Minecart.interact: ride it (not while sneaking, not when occupied)
    fn interact(&mut self, e: &mut EntityBase, ctx: &mut Ctx, player: usize, _main_hand: bool) -> crate::block::InteractionResult {
        if ctx.players[player].sneaking || Self::is_vehicle(e) {
            return crate::block::InteractionResult::Pass;
        }
        if crate::entity::riding::player_start_riding(ctx, player, e) {
            return crate::block::InteractionResult::Success;
        }
        crate::block::InteractionResult::Consume
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

impl Minecart {
    /// vanilla Minecart.activateMinecart: a powered activator rail ejects passengers and shakes
    fn activate(&mut self, e: &mut EntityBase, ctx: &mut Ctx, powered: bool) {
        if !powered {
            return;
        }
        if Self::is_vehicle(e) {
            crate::entity::riding::eject_passengers(ctx, e);
        }
        if Self::hurt_time(e) == 0 {
            let dir = e.data.int(data::HURT_DIR);
            e.data.set(data::HURT_DIR, DataValue::Int(-dir));
            e.data.set(data::HURT, DataValue::Int(10));
            Self::set_damage(e, 50.0);
            e.sync_velocity = true;
        }
    }
}
