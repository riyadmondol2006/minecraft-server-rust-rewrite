//! vanilla: `structure.templatesystem.RuleTest` (ore targets, `replace_single_block`, rule
//! processors). Shared with the structure module.

use mc_data::{Block, BlockState};
use serde_json::Value;

use super::FeatureLoader;
use super::predicate::BlockList;
use crate::density::DfError;
use crate::density::parse::PResult;
use crate::random::Rng;
use crate::valueprov::{get, get_f32, get_i32};

#[derive(Clone, Debug)]
pub enum RuleTest {
    AlwaysTrue,
    Block(Block),
    BlockState(BlockState),
    Tag(BlockList),
    RandomBlock(Block, f32),
    RandomBlockState(BlockState, f32),
    Height(i32, i32),
    AllOf(Vec<RuleTest>),
    AnyOf(Vec<RuleTest>),
    Not(Box<RuleTest>),
}

impl RuleTest {
    /// `RuleTest.CODEC` (dispatch on `predicate_type`).
    pub fn parse(l: &FeatureLoader, v: &Value) -> PResult<RuleTest> {
        let t = v.get("predicate_type").and_then(|t| t.as_str()).ok_or_else(|| DfError("rule test needs predicate_type".into()))?;
        let t = crate::density::parse::normalize_id(t);
        let list = |key: &str| -> PResult<Vec<RuleTest>> {
            let a = get(v, key)?.as_array().ok_or_else(|| DfError(format!("{key} must be a list")))?;
            a.iter().map(|x| RuleTest::parse(l, x)).collect()
        };
        Ok(match t.as_str() {
            "minecraft:always_true" => RuleTest::AlwaysTrue,
            "minecraft:block_match" => RuleTest::Block(l.block(get(v, "block")?)?),
            "minecraft:blockstate_match" => RuleTest::BlockState(l.block_state(get(v, "block_state")?)?),
            "minecraft:tag_match" => {
                let tag = get(v, "tag")?.as_str().ok_or_else(|| DfError("tag must be a string".into()))?;
                RuleTest::Tag(l.block_tag(tag)?)
            }
            "minecraft:random_block_match" => RuleTest::RandomBlock(l.block(get(v, "block")?)?, get_f32(v, "probability")?),
            "minecraft:random_blockstate_match" => {
                RuleTest::RandomBlockState(l.block_state(get(v, "block_state")?)?, get_f32(v, "probability")?)
            }
            "minecraft:height_match" => RuleTest::Height(get_i32(v, "min_inclusive")?, get_i32(v, "max_inclusive")?),
            "minecraft:all_of" => RuleTest::AllOf(list("rules")?),
            "minecraft:any_of" => RuleTest::AnyOf(list("rules")?),
            "minecraft:not" => RuleTest::Not(Box::new(RuleTest::parse(l, get(v, "rule")?)?)),
            other => return Err(DfError(format!("unknown rule test {other}"))),
        })
    }

    /// vanilla `RuleTest.test(state, pos, random)`.
    pub fn test(&self, s: BlockState, y: i32, r: &mut dyn Rng) -> bool {
        match self {
            RuleTest::AlwaysTrue => true,
            RuleTest::Block(b) => s.block() == *b,
            RuleTest::BlockState(b) => s == *b,
            RuleTest::Tag(l) => l.contains(s.block()),
            RuleTest::RandomBlock(b, p) => s.block() == *b && r.next_float() < *p,
            RuleTest::RandomBlockState(b, p) => s == *b && r.next_float() < *p,
            RuleTest::Height(min, max) => *min <= y && y <= *max,
            RuleTest::AllOf(v) => v.iter().all(|t| t.test(s, y, r)),
            RuleTest::AnyOf(v) => v.iter().any(|t| t.test(s, y, r)),
            RuleTest::Not(t) => !t.test(s, y, r),
        }
    }
}
