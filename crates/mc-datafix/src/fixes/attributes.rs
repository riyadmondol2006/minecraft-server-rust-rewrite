//! vanilla: AttributeModifierIdFix (3945)

use super::util::*;
use crate::engine::Fix;
use crate::types::TypeRef as R;
use crate::value::Value;

const ID_MAP: &[(&str, &str)] = &[
    ("736565d2-e1a7-403d-a3f8-1aeb3e302542", "minecraft:creative_mode_block_range"),
    ("98491ef6-97b1-4584-ae82-71a8cc85cf73", "minecraft:creative_mode_entity_range"),
    ("91aeaa56-376b-4498-935b-2f7f68070635", "minecraft:effect.speed"),
    ("7107de5e-7ce8-4030-940e-514c1f160890", "minecraft:effect.slowness"),
    ("af8b6e3f-3328-4c0a-aa36-5ba2bb9dbef3", "minecraft:effect.haste"),
    ("55fced67-e92a-486e-9800-b47f202c4386", "minecraft:effect.mining_fatigue"),
    ("648d7064-6a60-4f59-8abe-c2c23a6dd7a9", "minecraft:effect.strength"),
    ("c0105bf3-aef8-46b0-9ebc-92943757ccbe", "minecraft:effect.jump_boost"),
    ("22653b89-116e-49dc-9b6b-9971489b5be5", "minecraft:effect.weakness"),
    ("5d6f0ba2-1186-46ac-b896-c61c5cee99cc", "minecraft:effect.health_boost"),
    ("eae29cf0-701e-4ed6-883a-96f798f3dab5", "minecraft:effect.absorption"),
    ("03c3c89d-7037-4b42-869f-b146bcb64d2e", "minecraft:effect.luck"),
    ("cc5af142-2bd2-4215-b636-2605aed11727", "minecraft:effect.unluck"),
    ("6555be74-63b3-41f1-a245-77833b3c2562", "minecraft:evil"),
    ("1eaf83ff-7207-4596-b37a-d7a07b3ec4ce", "minecraft:powder_snow"),
    ("662a6b8d-da3e-4c1c-8813-96ea6097278d", "minecraft:sprinting"),
    ("020e0dfb-87ae-4653-9556-831010e291a0", "minecraft:attacking"),
    ("766bfa64-11f3-11ea-8d71-362b9e155667", "minecraft:baby"),
    ("7e0292f2-9434-48d5-a29f-9583af7df27f", "minecraft:covered"),
    ("9e362924-01de-4ddd-a2b2-d0f7a405a174", "minecraft:suffocating"),
    ("5cd17e52-a79a-43d3-a529-90fde04b181e", "minecraft:drinking"),
    ("b9766b59-9566-4402-bc1f-2ee2a276d836", "minecraft:baby"),
    ("49455a49-7ec5-45ba-b886-3b90b23a1718", "minecraft:attacking"),
    ("845db27c-c624-495f-8c9f-6020a9a58b6b", "minecraft:armor.boots"),
    ("d8499b04-0e66-4726-ab29-64469d734e0d", "minecraft:armor.leggings"),
    ("9f3d476d-c118-4544-8365-64846904b48e", "minecraft:armor.chestplate"),
    ("2ad3f246-fee1-4e67-b886-69fd380bb150", "minecraft:armor.helmet"),
    ("c1c72771-8b8e-ba4a-ace0-81a93c8928b2", "minecraft:armor.body"),
    ("b572ecd2-ac0c-4071-abde-9594af072a37", "minecraft:enchantment.fire_protection"),
    ("40a9968f-5c66-4e2f-b7f4-2ec2f4b3e450", "minecraft:enchantment.blast_protection"),
    ("07a65791-f64d-4e79-86c7-f83932f007ec", "minecraft:enchantment.respiration"),
    ("60b1b7db-fffd-4ad0-817c-d6c6a93d8a45", "minecraft:enchantment.aqua_affinity"),
    ("11dc269a-4476-46c0-aff3-9e17d7eb6801", "minecraft:enchantment.depth_strider"),
    ("87f46a96-686f-4796-b035-22e16ee9e038", "minecraft:enchantment.soul_speed"),
    ("b9716dbd-50df-4080-850e-70347d24e687", "minecraft:enchantment.soul_speed"),
    ("92437d00-c3a7-4f2e-8f6c-1f21585d5dd0", "minecraft:enchantment.swift_sneak"),
    ("5d3d087b-debe-4037-b53e-d84f3ff51f17", "minecraft:enchantment.sweeping_edge"),
    ("3ceb37c0-db62-46b5-bd02-785457b01d96", "minecraft:enchantment.efficiency"),
    ("cb3f55d3-645c-4f38-a497-9c13a33db5cf", "minecraft:base_attack_damage"),
    ("fa233e1c-4180-4865-b01b-bcce9785aca3", "minecraft:base_attack_speed"),
];
const NAME_MAP: &[(&str, &str)] = &[
    ("Random spawn bonus", "minecraft:random_spawn_bonus"),
    ("Random zombie-spawn bonus", "minecraft:zombie_random_spawn_bonus"),
    ("Leader zombie bonus", "minecraft:leader_zombie_bonus"),
    ("Zombie reinforcement callee charge", "minecraft:reinforcement_callee_charge"),
    ("Zombie reinforcement caller charge", "minecraft:reinforcement_caller_charge"),
];

/// `UUID.toString` of the int-array form (null unless exactly 4 ints).
fn uuid_string(v: Option<&Value>) -> Option<String> {
    let ints = v?.as_int_vec()?;
    if ints.len() != 4 {
        return None;
    }
    let msb = ((ints[0] as i64) << 32) | (ints[1] as i64 & 0xffff_ffff);
    let lsb = ((ints[2] as i64) << 32) | (ints[3] as i64 & 0xffff_ffff);
    let (m, l) = (msb as u64, lsb as u64);
    Some(format!("{:08x}-{:04x}-{:04x}-{:04x}-{:012x}", m >> 32, (m >> 16) & 0xffff, m & 0xffff, l >> 48, l & 0xffff_ffff_ffff))
}

/// vanilla: AttributeModifierIdFix.fixModifiers (Object2ObjectArrayMap: insertion order, put
/// replaces in place)
fn fix_modifiers(mods: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<(String, Value)> = Vec::new();
    let put = |out: &mut Vec<(String, Value)>, k: String, v: Value| match out.iter_mut().find(|(a, _)| *a == k) {
        Some(e) => e.1 = v,
        None => out.push((k, v)),
    };
    for m in mods {
        let uuid = uuid_string(m.get("uuid"));
        let name = m.get_str("name").unwrap_or("").to_owned();
        let from_uuid = uuid.as_deref().and_then(|u| ID_MAP.iter().find(|(a, _)| *a == u).map(|(_, b)| *b));
        let from_name = NAME_MAP.iter().find(|(a, _)| *a == name).map(|(_, b)| *b);
        let with_id = |id: &str| {
            let mut x = m.clone();
            x.set("id", Value::str(id));
            x.remove("uuid");
            x.remove("name");
            x
        };
        if let Some(id) = from_uuid {
            put(&mut out, id.to_owned(), with_id(id));
            continue;
        }
        if let Some(id) = from_name {
            match out.iter().find(|(a, _)| a == id).map(|(_, v)| v.clone()) {
                None => put(&mut out, id.to_owned(), with_id(id)),
                Some(mut pre) => {
                    let amount = pre.get("amount").and_then(Value::as_double).unwrap_or(0.0);
                    let added = m.get("amount").and_then(Value::as_double).unwrap_or(0.0);
                    pre.set("amount", Value::Double(amount + added));
                    put(&mut out, id.to_owned(), pre);
                }
            }
            continue;
        }
        let id = format!("minecraft:{}", uuid.as_deref().unwrap_or("unknown"));
        let v = with_id(&id);
        put(&mut out, id, v);
    }
    out.into_iter().map(|(_, v)| v).collect()
}

fn convert_entity_modifier(mut m: Value) -> Value {
    m.rename_field("UUID", "uuid");
    m.rename_field("Name", "name");
    m.rename_field("Amount", "amount");
    if let Some(op) = m.remove("Operation") {
        let s = match op.as_int().unwrap_or(0) {
            0 => "add_value",
            1 => "add_multiplied_base",
            2 => "add_multiplied_total",
            _ => "invalid",
        };
        m.set("operation", Value::str(s));
    }
    m
}

fn fix_attribute(mut a: Value) -> Value {
    a.rename_field("Name", "id");
    a.rename_field("Base", "base");
    if let Some(mods) = a.remove("Modifiers") {
        let new = match mods.stream() {
            Some(l) => Value::List(fix_modifiers(l.into_iter().map(convert_entity_modifier).collect())),
            None => mods,
        };
        a.set("modifiers", new);
    }
    a
}

fn fix_entity(v: &mut Value) {
    if let Some(attrs) = v.remove("Attributes") {
        let new = match attrs.stream() {
            Some(l) => Value::List(l.into_iter().map(fix_attribute).collect()),
            None => attrs,
        };
        v.set("attributes", new);
    }
}

pub fn attribute_modifier_id_fix(key: u32) -> Fix {
    fix(
        key,
        "AttributeIdFix",
        vec![
            on(R::ItemStack, |v, _| {
                if let Some(c) = v.get_mut("components") {
                    c.update("minecraft:attribute_modifiers", |am| {
                        am.update("modifiers", |m| {
                            if let Some(l) = m.stream() {
                                *m = Value::List(fix_modifiers(l));
                            }
                        })
                    });
                }
                Ok(())
            }),
            on(R::Entity, |v, _| {
                fix_entity(v);
                Ok(())
            }),
            on(R::Player, |v, _| {
                fix_entity(v);
                Ok(())
            }),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uuid_format() {
        let u = uuid_string(Some(&Value::IntArray(vec![1, 2, 3, 4]))).unwrap();
        assert_eq!(u, "00000001-0000-0002-0000-000300000004");
        let v = Value::IntArray(vec![-1832883830, -1255781725, -1449722418, -1426713003]);
        assert_eq!(uuid_string(Some(&v)).unwrap().len(), 36);
    }
}
