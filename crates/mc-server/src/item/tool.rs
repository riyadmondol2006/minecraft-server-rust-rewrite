//! vanilla `Tool` data component (`minecraft:tool`): mining speed and correct-tool rules.
//!
//! OWNERSHIP: agent C (items). Enchantments (efficiency), effects (haste, mining fatigue) and
//! attributes (mining_efficiency, submerged/airborne modifiers beyond the on-ground rule) are
//! not applied yet.

use mc_data::BlockState;
use mc_nbt::Tag;

use super::ItemStack;

/// vanilla `Tool.Rule`
#[derive(Clone, Debug)]
pub struct Rule {
    /// HolderSet: `#tag`, single id, or list of ids
    pub blocks: Vec<String>,
    pub speed: Option<f32>,
    pub correct_for_drops: Option<bool>,
}

/// vanilla `Tool`
#[derive(Clone, Debug)]
pub struct Tool {
    pub rules: Vec<Rule>,
    pub default_mining_speed: f32,
    pub damage_per_block: i32,
    pub can_destroy_blocks_in_creative: bool,
}

fn holder_set(t: &Tag) -> Vec<String> {
    match t {
        Tag::String(s) => vec![s.clone()],
        Tag::List(l) => l.iter().filter_map(|e| e.as_str().map(str::to_owned)).collect(),
        _ => Vec::new(),
    }
}

fn from_json_holder_set(v: &serde_json::Value) -> Vec<String> {
    match v {
        serde_json::Value::String(s) => vec![s.clone()],
        serde_json::Value::Array(a) => a.iter().filter_map(|e| e.as_str().map(str::to_owned)).collect(),
        _ => Vec::new(),
    }
}

impl Tool {
    /// The stack's `minecraft:tool` (patch first, then the item's default component).
    pub fn of(s: &ItemStack) -> Option<Tool> {
        if s.is_empty() || s.is_removed("minecraft:tool") {
            return None;
        }
        if let Some(Tag::Compound(c)) = s.get("minecraft:tool") {
            let rules = match c.get("rules") {
                Some(Tag::List(l)) => l
                    .as_compounds()
                    .iter()
                    .map(|r| Rule {
                        blocks: r.get("blocks").map(holder_set).unwrap_or_default(),
                        speed: r.get("speed").and_then(|v| v.as_f64()).map(|v| v as f32),
                        correct_for_drops: r.get("correct_for_drops").and_then(|v| v.as_bool()),
                    })
                    .collect(),
                _ => Vec::new(),
            };
            return Some(Tool {
                rules,
                default_mining_speed: c.get("default_mining_speed").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
                damage_per_block: c.get("damage_per_block").and_then(|v| v.as_i32()).unwrap_or(1),
                can_destroy_blocks_in_creative: c.get("can_destroy_blocks_in_creative").and_then(|v| v.as_bool()).unwrap_or(true),
            });
        }
        let d = super::default_components(s.item)?.get("minecraft:tool")?;
        let rules = d
            .get("rules")
            .and_then(|r| r.as_array())
            .map(|a| {
                a.iter()
                    .map(|r| Rule {
                        blocks: r.get("blocks").map(from_json_holder_set).unwrap_or_default(),
                        speed: r.get("speed").and_then(|v| v.as_f64()).map(|v| v as f32),
                        correct_for_drops: r.get("correct_for_drops").and_then(|v| v.as_bool()),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Tool {
            rules,
            default_mining_speed: d.get("default_mining_speed").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
            damage_per_block: d.get("damage_per_block").and_then(|v| v.as_i64()).unwrap_or(1) as i32,
            can_destroy_blocks_in_creative: d.get("can_destroy_blocks_in_creative").and_then(|v| v.as_bool()).unwrap_or(true),
        })
    }

    /// vanilla `Tool.getMiningSpeed`
    pub fn mining_speed(&self, state: BlockState) -> f32 {
        for r in &self.rules {
            if let Some(sp) = r.speed
                && rule_contains(r, state)
            {
                return sp;
            }
        }
        self.default_mining_speed
    }

    /// vanilla `Tool.isCorrectForDrops`
    pub fn is_correct_for_drops(&self, state: BlockState) -> bool {
        for r in &self.rules {
            if let Some(c) = r.correct_for_drops
                && rule_contains(r, state)
            {
                return c;
            }
        }
        false
    }
}

fn rule_contains(r: &Rule, state: BlockState) -> bool {
    let name = state.block().name();
    r.blocks.iter().any(|b| {
        if let Some(tag) = b.strip_prefix('#') {
            crate::block::tags::state_has(state, tag)
        } else {
            mc_registry::qualified(b) == name
        }
    })
}

/// vanilla `ItemStack.isCorrectToolForDrops(state)`
pub fn is_correct_tool_for_drops(s: &ItemStack, state: BlockState) -> bool {
    Tool::of(s).is_some_and(|t| t.is_correct_for_drops(state))
}

/// vanilla `ItemStack.getDestroySpeed(state)`
pub fn destroy_speed(s: &ItemStack, state: BlockState) -> f32 {
    Tool::of(s).map(|t| t.mining_speed(state)).unwrap_or(1.0)
}
