//! `newworld <dir> [key=value ...]` — create a world with `create_new_world`.
//! keys: seed (number or text, empty = random), preset (level-type), flat (generator-settings JSON),
//! structures=true|false, bonus=true|false, hardcore, difficulty, gamemode, name, commands,
//! rule:<name>=<value>, daytime, gametime, rain=true, border=<size>, packs=<comma list>
use mc_anvil::*;

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = std::path::PathBuf::from(args.next().expect("dir"));
    let mut o = NewWorldOptions::default();
    for a in args {
        let (k, v) = a.split_once('=').expect("key=value");
        match k {
            "seed" => o.seed = SeedInput::Text(v.to_string()),
            "preset" => o.preset = WorldPreset::from_level_type(v),
            "flat" => o.generator_settings_json = Some(v.to_string()),
            "structures" => o.generate_structures = v == "true",
            "bonus" => o.bonus_chest = v == "true",
            "hardcore" => o.hardcore = v == "true",
            "difficulty" => o.difficulty = Difficulty::by_name(v).expect("difficulty"),
            "locked" => o.difficulty_locked = v == "true",
            "gamemode" => o.game_mode = GameType::by_name(v).expect("gamemode"),
            "name" => o.level_name = v.to_string(),
            "commands" => o.allow_commands = v == "true",
            "daytime" => o.day_time = Some(v.parse().unwrap()),
            "gametime" => o.game_time = v.parse().unwrap(),
            "rain" => o.weather = Some(Weather { raining: v == "true", rain_time: 24000, thunder_time: 24000, ..Default::default() }),
            "border" => {
                o.world_borders = vec![(
                    "minecraft:overworld".into(),
                    WorldBorderSettings { size: v.parse().unwrap(), lerp_target: v.parse().unwrap(), ..Default::default() },
                )]
            }
            "packs" => {
                let enabled: Vec<String> = v.split(',').map(str::to_string).collect();
                o.data_packs = Some(DataPackConfig {
                    disabled: ["minecart_improvements", "redstone_experiments", "trade_rebalance"]
                        .iter()
                        .filter(|p| !enabled.iter().any(|e| e == *p))
                        .map(|s| s.to_string())
                        .collect(),
                    enabled,
                });
            }
            "spawn" => {
                let p: Vec<i32> = v.split(',').map(|n| n.parse().unwrap()).collect();
                o.spawn = Some(RespawnData { pos: [p[0], p[1], p[2]], ..Default::default() });
            }
            _ if k.starts_with("rule:") => {
                let def = mc_anvil::gamerules::rule_def(&k[5..]).expect("rule");
                o.game_rules.push((k[5..].to_string(), def.parse(v).unwrap()));
            }
            _ => panic!("unknown key {k}"),
        }
    }
    let c = create_new_world(&dir, &o, None).unwrap();
    println!("seed={}", c.seed);
}
