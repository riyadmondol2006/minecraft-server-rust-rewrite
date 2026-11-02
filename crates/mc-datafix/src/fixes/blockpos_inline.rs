//! vanilla: InlineBlockPosFormatFix (4314)

use super::util::*;
use crate::engine::Fix;
use crate::map;
use crate::types::TypeRef as R;
use crate::value::Value;

fn living(v: &mut Value) {
    fix_inline_block_pos(v, "SleepingX", "SleepingY", "SleepingZ", "sleeping_pos");
}

fn player(v: &mut Value) {
    living(v);
    let (Some(x), Some(y), Some(z)) = (
        v.get("SpawnX").and_then(Value::as_number),
        v.get("SpawnY").and_then(Value::as_number),
        v.get("SpawnZ").and_then(Value::as_number),
    ) else {
        return entered_nether(v);
    };
    let mut respawn = map! { "pos" => Value::IntArray(vec![x.int_value(), y.int_value(), z.int_value()]) };
    for (from, to) in [("SpawnAngle", "angle"), ("SpawnDimension", "dimension"), ("SpawnForced", "forced")] {
        if let Some(val) = v.get(from) {
            respawn.set(to, val.clone());
        }
    }
    for f in ["SpawnX", "SpawnY", "SpawnZ", "SpawnAngle", "SpawnDimension", "SpawnForced"] {
        v.remove(f);
    }
    v.set("respawn", respawn);
    entered_nether(v);
}

fn entered_nether(v: &mut Value) {
    if let Some(p) = v.remove("enteredNetherPosition") {
        let c = |k: &str| Value::Double(p.get(k).and_then(Value::as_double).unwrap_or(0.0));
        v.set("entered_nether_pos", Value::List(vec![c("x"), c("y"), c("z")]));
    }
}

pub fn inline_block_pos_format_fix(key: u32) -> Fix {
    fix(
        key,
        "InlineBlockPosFormatFix",
        vec![
            on(R::Player, |v, _| {
                player(v);
                Ok(())
            }),
            on(R::Entity, |v, _| {
                living(v);
                match crate::engine::choice_key(v).as_deref() {
                    Some("minecraft:vex") => {
                        v.rename_field("LifeTicks", "life_ticks");
                        fix_inline_block_pos(v, "BoundX", "BoundY", "BoundZ", "bound_pos");
                    }
                    Some("minecraft:phantom") => {
                        v.rename_field("Size", "size");
                        fix_inline_block_pos(v, "AX", "AY", "AZ", "anchor_pos");
                    }
                    Some("minecraft:turtle") => {
                        v.remove("TravelPosX");
                        v.remove("TravelPosY");
                        v.remove("TravelPosZ");
                        fix_inline_block_pos(v, "HomePosX", "HomePosY", "HomePosZ", "home_pos");
                        v.rename_field("HasEgg", "has_egg");
                    }
                    Some("minecraft:item_frame" | "minecraft:glow_item_frame" | "minecraft:painting" | "minecraft:leash_knot") => {
                        fix_inline_block_pos(v, "TileX", "TileY", "TileZ", "block_pos");
                    }
                    _ => {}
                }
                Ok(())
            }),
        ],
    )
}
