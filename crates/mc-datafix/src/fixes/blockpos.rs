//! vanilla: BlockPosFormatAndRenamesFix (3813)

use super::util::*;
use crate::engine::{Fix, Rule};
use crate::types::TypeRef as R;
use crate::value::Value;

const PATROLLING: [&str; 6] =
    ["minecraft:witch", "minecraft:ravager", "minecraft:pillager", "minecraft:illusioner", "minecraft:evoker", "minecraft:vindicator"];

/// `Dynamic.renameAndFixField(old, new, fixBlockPos)`
fn rename_pos(v: &mut Value, old: &str, new: &str) {
    if let Some(mut x) = v.remove(old) {
        fix_block_pos(&mut x);
        v.set(new, x);
    }
}

fn named_fields(t: R, id: &'static str, fields: &'static [(&'static str, &'static str)]) -> Rule {
    on_named(t, id, move |v, _| {
        for (a, b) in fields {
            rename_pos(v, a, b);
        }
        Ok(())
    })
}

pub fn block_pos_format_and_renames(key: u32) -> Fix {
    let mut rules = vec![
        named_fields(R::Entity, "minecraft:bee", &[("HivePos", "hive_pos"), ("FlowerPos", "flower_pos")]),
        named_fields(R::Entity, "minecraft:end_crystal", &[("BeamTarget", "beam_target")]),
        named_fields(R::Entity, "minecraft:wandering_trader", &[("WanderTarget", "wander_target")]),
    ];
    for m in PATROLLING {
        rules.push(named_fields(R::Entity, m, &[("PatrolTarget", "patrol_target")]));
    }
    rules.push(on(R::Entity, |v, _| {
        rename_pos(v, "Leash", "leash");
        Ok(())
    }));
    rules.push(named_fields(R::BlockEntity, "minecraft:beehive", &[("FlowerPos", "flower_pos")]));
    rules.push(named_fields(R::BlockEntity, "minecraft:end_gateway", &[("ExitPortal", "exit_portal")]));
    rules.push(on(R::SavedDataMapData, |v, cx| {
        v.update("data", |d| {
            d.update("frames", |f| {
                let l = f.stream().unwrap_or_default();
                *f = Value::List(
                    l.into_iter()
                        .map(|mut fr| {
                            rename_pos(&mut fr, "Pos", "pos");
                            fr.rename_field("Rotation", "rotation");
                            fr.rename_field("EntityId", "entity_id");
                            fr
                        })
                        .collect(),
                );
            });
            d.update("banners", |b| {
                let l = b.stream().unwrap_or_default();
                *b = Value::List(
                    l.into_iter()
                        .map(|mut ba| {
                            ba.rename_field("Pos", "pos");
                            ba.rename_field("Color", "color");
                            ba.rename_field("Name", "name");
                            ba
                        })
                        .collect(),
                );
            });
        });
        cx.reread(v, R::SavedDataMapData);
        Ok(())
    }));
    rules.push(on(R::ItemStack, |v, _| {
        if v.get_str("id") == Some("minecraft:compass")
            && let Some(tag) = v.get_mut("tag")
        {
            tag.update("LodestonePos", fix_block_pos);
        }
        Ok(())
    }));
    fix_t(key, "BlockPosFormatAndRenamesFix", rules)
}
