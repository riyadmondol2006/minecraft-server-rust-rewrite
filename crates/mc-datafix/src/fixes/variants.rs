//! vanilla: EntitySpawnerItemVariantComponentFix (4299)

use super::util::*;
use crate::engine::Fix;
use crate::types::TypeRef as R;
use crate::value::Value;

fn pattern(v: i32) -> &'static str {
    match v & 0xffff {
        1 => "flopper",
        256 => "sunstreak",
        257 => "stripey",
        512 => "snooper",
        513 => "glitter",
        768 => "dasher",
        769 => "blockfish",
        1024 => "brinely",
        1025 => "betty",
        1280 => "spotty",
        1281 => "clayfish",
        _ => "kob",
    }
}

pub fn entity_spawner_item_variant_component_fix(key: u32) -> Fix {
    fix(
        key,
        "ItemStack bucket_entity_data variants to separate components",
        vec![on(R::ItemStack, |v, _| {
            let id = v.get_str("id").unwrap_or("").to_owned();
            let Some(c) = v.get_mut("components") else { return Ok(()) };
            let bucket = c.get("minecraft:bucket_entity_data").cloned();
            match id.as_str() {
                "minecraft:salmon_bucket" => {
                    if let Some(t) = bucket.as_ref().and_then(|b| b.get("type")).cloned() {
                        c.update("minecraft:bucket_entity_data", |b| {
                            b.remove("type");
                        });
                        c.set("minecraft:salmon/size", t);
                    }
                }
                "minecraft:axolotl_bucket" => {
                    if let Some(n) = bucket.as_ref().and_then(|b| b.get("Variant")).and_then(Value::as_number) {
                        let s = match n.int_value() {
                            1 => "wild",
                            2 => "gold",
                            3 => "cyan",
                            4 => "blue",
                            _ => "lucy",
                        };
                        c.update("minecraft:bucket_entity_data", |b| {
                            b.remove("Variant");
                        });
                        c.set("minecraft:axolotl/variant", Value::str(s));
                    }
                }
                "minecraft:tropical_fish_bucket" => {
                    if let Some(n) = bucket.as_ref().and_then(|b| b.get("BucketVariantTag")).and_then(Value::as_number) {
                        let p = n.int_value();
                        c.update("minecraft:bucket_entity_data", |b| {
                            b.remove("BucketVariantTag");
                        });
                        c.set("minecraft:tropical_fish/pattern", Value::str(pattern(p)));
                        c.set("minecraft:tropical_fish/base_color", Value::str(dye_color_name((p >> 16) & 255)));
                        c.set("minecraft:tropical_fish/pattern_color", Value::str(dye_color_name((p >> 24) & 255)));
                    }
                }
                "minecraft:painting" => {
                    let Some(ed) = c.get("minecraft:entity_data").cloned() else { return Ok(()) };
                    if ed.get_str("id") != Some("minecraft:painting") {
                        return Ok(());
                    }
                    let variant = ed.get("variant").cloned();
                    let mut rest = ed.clone();
                    rest.remove("variant");
                    let mut no_id = rest.clone();
                    no_id.remove("id");
                    if matches!(&no_id, Value::Compound(m) if m.is_empty()) {
                        c.remove("minecraft:entity_data");
                    } else {
                        c.set("minecraft:entity_data", rest);
                    }
                    if let Some(x) = variant {
                        c.set("minecraft:painting/variant", x);
                    }
                }
                _ => {}
            }
            Ok(())
        })],
    )
}
