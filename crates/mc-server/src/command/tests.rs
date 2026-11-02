//! Differential test of command parsing against the official server (agent C).
//!
//! Inputs (dev-only, not committed): `run/gameplay-c/cmd_lines.json` from
//! `tools/oracle-c/gen_command_corpus.py` and `run/gameplay-c/cmd_expected.json` from
//! `tools/oracle-c/run.sh commands ...` (vanilla `dispatcher.parse` + `finishParsing` checks as the
//! console). Run with `cargo test -p mc-server --lib command::tests -- --ignored --nocapture`.

use super::reader::CmdError;
use super::source::CmdSource;
use super::tree;

fn key_args(e: &CmdError) -> (String, Vec<String>) {
    match &e.message.content {
        mc_protocol::text::Content::Translatable { key, with, .. } => (key.clone(), with.iter().map(|c| c.to_plain()).collect()),
        _ => (String::new(), vec![e.message.to_plain()]),
    }
}

#[test]
#[ignore = "needs run/gameplay-c/cmd_{lines,expected}.json from the oracle"]
fn command_parse_differential() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/gameplay-c");
    let (Ok(lines), Ok(expected)) =
        (std::fs::read_to_string(root.join("cmd_lines.json")), std::fs::read_to_string(root.join("cmd_expected.json")))
    else {
        eprintln!("no oracle data; skipping");
        return;
    };
    crate::item::resources::install_vanilla_for_tests().expect("vanilla data");
    let lines: Vec<String> = serde_json::from_str(&lines).unwrap();
    let expected: Vec<serde_json::Value> = serde_json::from_str(&expected).unwrap();
    assert_eq!(lines.len(), expected.len());
    let src = CmdSource::console_for_tests();
    let (mut equal, mut ok_both, mut fail_both) = (0, 0, 0);
    let mut by_key: std::collections::BTreeMap<String, (usize, usize)> = Default::default();
    let mut shown = 0;
    for (line, exp) in lines.iter().zip(&expected) {
        let p = tree::parse(line, &src);
        let got = tree::check(&p);
        let exp_ok = exp["ok"].as_bool().unwrap_or(false);
        let exp_key = exp["message"]["key"].as_str().unwrap_or("").to_owned();
        let exp_args: Vec<String> =
            exp["message"]["args"].as_array().map(|a| a.iter().map(|v| v.as_str().unwrap_or("").to_owned()).collect()).unwrap_or_default();
        let exp_text = exp["message"]["text"].as_str().map(str::to_owned);
        let exp_cursor = exp["cursor"].as_i64().unwrap_or(-1) as i32;
        let same = match (&got, exp_ok) {
            (Ok(()), true) => {
                ok_both += 1;
                true
            }
            (Err(e), false) => {
                fail_both += 1;
                let (k, a) = key_args(e);
                let msg_same = match &exp_text {
                    Some(t) => k.is_empty() && a.first() == Some(t),
                    None => k == exp_key && a == exp_args,
                };
                msg_same && e.cursor == exp_cursor
            }
            _ => false,
        };
        let entry = by_key.entry(if exp_ok { "<ok>".into() } else { exp_key.clone() }).or_default();
        entry.0 += 1;
        if same {
            equal += 1;
            entry.1 += 1;
        } else if shown < 100000 {
            shown += 1;
            let mine = match &got {
                Ok(()) => "ok".to_owned(),
                Err(e) => format!("{:?} @{}", key_args(e), e.cursor),
            };
            eprintln!(
                "DIFF `{line}`\n  vanilla: {} {exp_key} {exp_args:?} {exp_text:?} @{exp_cursor}\n  mcrs:    {mine}",
                if exp_ok { "ok" } else { "err" }
            );
        }
    }
    eprintln!("command parse differential: {equal}/{} equal (both ok {ok_both}, both failing {fail_both})", lines.len());
    for (k, (n, eq)) in &by_key {
        if eq != n {
            eprintln!("  {k}: {eq}/{n}");
        }
    }
    assert!(equal * 100 >= lines.len() * 90, "match rate below 90%");
}

/// Execution on a real (flat, player-less) game: `/execute` chains, conditions, `store`,
/// scoreboard and command storage, through the console entry point.
#[test]
fn execute_chains_scoreboard_and_storage() {
    let Some(mut w) = crate::block::testkit::TestWorld::flat(1) else {
        eprintln!("no server.jar; skipping");
        return;
    };
    let score = |h: &str, o: &str| super::scoreboard::with(|sb| sb.get_score(h, o));
    w.run("scoreboard objectives add t_exec dummy");
    w.run("scoreboard players set #a t_exec 5");
    assert_eq!(score("#a", "t_exec"), Some(5));
    // condition + modifier chain
    w.run("execute if score #a t_exec matches 5 run scoreboard players add #a t_exec 1");
    assert_eq!(score("#a", "t_exec"), Some(6));
    w.run("execute unless score #a t_exec matches 6 run scoreboard players add #a t_exec 100");
    assert_eq!(score("#a", "t_exec"), Some(6));
    // store result (scaled) into command storage
    w.run("execute store result storage t_exec:s v int 2 run scoreboard players get #a t_exec");
    let st = super::storage::get("t_exec:s").expect("storage written");
    assert_eq!(st.get("v"), Some(&mc_nbt::Tag::Int(12)));
    // store success into a score; operations
    w.run("scoreboard players set #b t_exec 7");
    w.run("scoreboard players operation #a t_exec %= #b t_exec");
    assert_eq!(score("#a", "t_exec"), Some(6));
    w.run("scoreboard players operation #a t_exec >< #b t_exec");
    assert_eq!((score("#a", "t_exec"), score("#b", "t_exec")), (Some(7), Some(6)));
    w.run("execute store success score #c t_exec run data get storage t_exec:s v");
    assert_eq!(score("#c", "t_exec"), Some(1));
    // data modify on storage
    w.run("data modify storage t_exec:s list set value [1,2]");
    w.run("data modify storage t_exec:s list append value 3");
    let st = super::storage::get("t_exec:s").unwrap();
    assert_eq!(st.get("list").map(super::cmds_data::pretty).as_deref(), Some("[1, 2, 3]"));
    // a parse error runs nothing
    w.run("scoreboard players set #a t_exec notanumber");
    assert_eq!(score("#a", "t_exec"), Some(7));
    // execute in another dimension + positioned keeps working without an entity
    w.run("execute in minecraft:the_nether positioned 0 64 0 run scoreboard players set #d t_exec 1");
    assert_eq!(score("#d", "t_exec"), Some(1));
    // teams
    w.run("team add t_exec_team");
    w.run("team join t_exec_team #a");
    assert_eq!(super::scoreboard::with(|sb| sb.team_of("#a")).as_deref(), Some("t_exec_team"));
}

/// `/loot spawn … loot <table>` and `… mine <pos>` through the loot engine (item entities).
#[test]
fn loot_command_spawns_items() {
    let Some(mut w) = crate::block::testkit::TestWorld::flat(1) else { return };
    let before = w.g.levels[0].entities.len();
    w.run("loot spawn 0.5 70 0.5 loot minecraft:blocks/stone");
    assert_eq!(w.g.levels[0].entities.len(), before + 1, "one cobblestone item entity");
    // superflat: grass block at y=-61 (vanilla classic flat: bedrock, 2 dirt, grass)
    w.run("setblock 1 70 1 minecraft:oak_log");
    w.run("loot spawn 0.5 71 0.5 mine 1 70 1");
    assert_eq!(w.g.levels[0].entities.len(), before + 2, "the log drops itself");
    // unknown table: parse error, nothing spawned
    w.run("loot spawn 0.5 70 0.5 loot minecraft:nosuch");
    assert_eq!(w.g.levels[0].entities.len(), before + 2);
}
