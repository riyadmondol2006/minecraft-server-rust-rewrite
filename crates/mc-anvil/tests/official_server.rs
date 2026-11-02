//! Differential tests: worlds created by `create_new_world` are loaded by the OFFICIAL 26.3
//! server (`server.jar` in the repo root, Java 25) and the effective settings are checked through
//! its console output and the files it saves. Ignored by default (needs Java + the jar, ~30 s each):
//! `cargo test -p mc-anvil --test official_server -- --ignored --nocapture`
//! Servers use ports 25640-25659 and run under `run/storage2/official/`.
use mc_anvil::*;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

struct Run {
    world: PathBuf,
    log: String,
}

/// Run the official server in `dir` (world folder `dir/world` must already exist), send
/// `commands` once it is ready, stop it, and return the console log.
fn run_server(dir: &Path, port: u16, props: &[&str], commands: &[&str]) -> Run {
    let jar = repo().join("server.jar");
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
    let mut p = String::new();
    for kv in [
        &format!("server-port={port}")[..],
        "online-mode=false",
        "view-distance=2",
        "simulation-distance=2",
        "server-ip=127.0.0.1",
        "enable-rcon=false",
        "enable-query=false",
        "management-server-enabled=false",
        "spawn-chunk-radius=0",
    ]
    .iter()
    .chain(props.iter())
    {
        p.push_str(kv);
        p.push('\n');
    }
    std::fs::write(dir.join("server.properties"), p).unwrap();
    let log_path = dir.join("console.log");
    let out = std::fs::File::create(&log_path).unwrap();
    let mut child = Command::new("java")
        .args(["-Xmx1G", "-jar"])
        .arg(&jar)
        .arg("nogui")
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(out.try_clone().unwrap())
        .stderr(out)
        .spawn()
        .expect("java");
    let mut stdin = child.stdin.take().unwrap();
    let wait_for = |needle: &str, secs: u64| -> bool {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(secs) {
            if std::fs::read_to_string(&log_path).unwrap_or_default().contains(needle) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        false
    };
    let ready = wait_for("Done (", 120);
    if ready {
        for c in commands {
            writeln!(stdin, "{c}").unwrap();
            std::thread::sleep(Duration::from_millis(1200));
        }
    }
    let _ = writeln!(stdin, "stop");
    drop(stdin);
    let t = Instant::now();
    loop {
        if let Ok(Some(_)) = child.try_wait() {
            break;
        }
        if t.elapsed() > Duration::from_secs(90) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("server did not stop");
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let log = std::fs::read_to_string(&log_path).unwrap();
    assert!(ready, "server never became ready:\n{log}");
    Run { world: dir.join("world"), log }
}

fn fresh(name: &str) -> PathBuf {
    let d = repo().join("run/storage2/official").join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// No server-reported problems about world data (offline-mode and JVM warnings are expected).
fn assert_clean(r: &Run) {
    for line in r.log.lines().filter(|l| !l.starts_with("Unpacking ") && !l.starts_with("WARNING: ")) {
        let l = line.to_lowercase();
        let bad = (l.contains("/error]")
            || l.contains("exception")
            || l.contains("failed")
            || l.contains("data fixer")
            || l.contains("datafix"))
            && !l.contains("failed to start")
            || l.contains("/warn]")
                && !(l.contains("offline") || l.contains("handledisconnection") /* some local client probed the port */ || l.contains("requires features") || l.contains("missing features") || l.contains("insecure") || l.contains("authenticate") || l.contains("online-mode") || l.contains("opens up the ability") || l.contains("server.properties"));
        assert!(!bad, "unexpected server log line: {line}\n--- full log:\n{}", r.log);
    }
}

fn has(r: &Run, s: &str) {
    assert!(r.log.contains(s), "log lacks {s:?}:\n{}", r.log);
}

fn make(dir: &Path, o: &NewWorldOptions) -> CreatedWorld {
    create_new_world(&dir.join("world"), o, None).unwrap()
}

#[test]
#[ignore = "needs Java and the user's server.jar"]
fn numeric_seed_rules_gamemode_loaded_by_official_server() {
    let d = fresh("numeric");
    let o = NewWorldOptions {
        level_name: "NumericW".into(),
        seed: SeedInput::Numeric(4242),
        difficulty: Difficulty::Hard,
        game_mode: GameType::Creative,
        allow_commands: true,
        game_rules: vec![
            ("keep_inventory".into(), RuleValue::Bool(true)),
            ("random_tick_speed".into(), RuleValue::Int(17)),
            ("pvp".into(), RuleValue::Bool(false)),
        ],
        ..Default::default()
    };
    make(&d, &o);
    // properties deliberately disagree about seed/type: the world files must win. `gamemode` and
    // `difficulty` are the exceptions: vanilla applies them from server.properties on every start.
    let r = run_server(
        &d,
        25640,
        &["level-seed=999", "level-type=minecraft:flat", "gamemode=creative", "difficulty=hard"],
        &["seed", "gamerule keep_inventory", "gamerule random_tick_speed", "gamerule pvp", "difficulty"],
    );
    assert_clean(&r);
    has(&r, "Seed: [4242]");
    has(&r, "keep_inventory is currently set to true");
    has(&r, "random_tick_speed is currently set to 17");
    has(&r, "pvp is currently set to false");
    has(&r, "The difficulty is Hard");
    has(&r, "ServerLevel[NumericW]");
    let s = WorldSettings::load(&r.world).unwrap();
    assert_eq!(s.world_gen.options.seed, 4242);
    assert_eq!(s.level.game_type, GameType::Creative);
    assert!(s.level.allow_commands);
    assert!(s.level.initialized, "server initialized the new world");
    assert_eq!(s.game_rules.get_int("random_tick_speed"), Some(17));
    assert_eq!(s.game_rules.get_bool("pvp"), Some(false));
    assert!(matches!(s.world_gen.dimensions.overworld().unwrap().generator, Generator::Noise { .. }));
    assert_eq!(s.level.server_brands, ["vanilla"]);
}

#[test]
#[ignore = "needs Java and the user's server.jar"]
fn text_seed_and_amplified() {
    let d = fresh("text");
    let o = NewWorldOptions { seed: SeedInput::Text("Hello World".into()), preset: WorldPreset::Amplified, ..Default::default() };
    let c = make(&d, &o);
    assert_eq!(c.seed, -862_545_276, "String.hashCode(\"Hello World\")");
    let r = run_server(&d, 25641, &["level-seed=1"], &["seed"]);
    assert_clean(&r);
    has(&r, "Seed: [-862545276]");
    let s = WorldSettings::load(&r.world).unwrap();
    match &s.world_gen.dimensions.overworld().unwrap().generator {
        Generator::Noise { settings, .. } => assert_eq!(settings.id(), Some("minecraft:amplified")),
        g => panic!("{g:?}"),
    }
}

#[test]
#[ignore = "needs Java and the user's server.jar"]
fn custom_flat_world_is_generated_flat() {
    let d = fresh("flat");
    let json = r##"{"biome":"minecraft:desert","lakes":false,"features":false,"structure_overrides":"minecraft:villages","layers":[{"block":"minecraft:bedrock","height":1},{"block":"minecraft:stone","height":20},{"block":"minecraft:sand","height":3}]}"##;
    let o = NewWorldOptions {
        seed: SeedInput::Numeric(-77),
        preset: WorldPreset::Flat,
        generator_settings_json: Some(json.into()),
        generate_structures: false,
        ..Default::default()
    };
    make(&d, &o);
    let r = run_server(&d, 25642, &["level-seed=5", "level-type=minecraft:normal", "generate-structures=true"], &["seed"]);
    assert_clean(&r);
    has(&r, "Seed: [-77]");
    let s = WorldSettings::load(&r.world).unwrap();
    assert!(!s.world_gen.options.generate_structures);
    match &s.world_gen.dimensions.overworld().unwrap().generator {
        Generator::Flat(f) => {
            assert_eq!(f.layers.len(), 3);
            assert_eq!(f.structure_overrides, Some(HolderSet::Direct(vec!["minecraft:villages".into()])));
        }
        g => panic!("{g:?}"),
    }
    // 24 layers from y=-64: the server spawns the player on top of them
    assert_eq!(s.level.spawn.pos[1], -64 + 24, "flat spawn height proves flat generation");
}

#[test]
#[ignore = "needs Java and the user's server.jar"]
fn hardcore_large_biomes_extreme_seed() {
    let d = fresh("hardcore");
    let o = NewWorldOptions {
        seed: SeedInput::Text("9223372036854775807".into()),
        preset: WorldPreset::LargeBiomes,
        hardcore: true,
        bonus_chest: true,
        ..Default::default()
    };
    make(&d, &o);
    let r = run_server(&d, 25643, &["hardcore=false", "difficulty=easy"], &["seed", "difficulty"]);
    assert_clean(&r);
    has(&r, "Seed: [9223372036854775807]");
    has(&r, "The difficulty is Hard"); // hardcore forces hard
    let s = WorldSettings::load(&r.world).unwrap();
    assert!(s.level.difficulty.hardcore);
    assert!(s.world_gen.options.bonus_chest);
}

#[test]
#[ignore = "needs Java and the user's server.jar"]
fn time_weather_border_spawn() {
    let d = fresh("time");
    let o = NewWorldOptions {
        seed: SeedInput::Numeric(1),
        preset: WorldPreset::SingleBiomeSurface,
        day_time: Some(13_000),
        game_time: 5_000,
        weather: Some(Weather { raining: true, rain_time: 24_000, thunder_time: 30_000, clear_weather_time: 0, thundering: false }),
        world_borders: vec![(
            "minecraft:overworld".into(),
            WorldBorderSettings { size: 500.0, lerp_target: 500.0, center_x: 100.0, ..Default::default() },
        )],
        spawn: Some(RespawnData { pos: [10, 70, -10], ..Default::default() }),
        ..Default::default()
    };
    make(&d, &o);
    let r = run_server(&d, 25644, &[], &["worldborder get", "time query gametime"]);
    assert_clean(&r);
    has(&r, "The world border is currently 500 block(s) wide");
    let s = WorldSettings::load(&r.world).unwrap();
    assert!(s.level.game_time >= 5_000 && s.level.game_time < 5_000 + 20_000);
    assert_eq!(s.level.spawn.pos, [10, 70, -10], "explicit spawn kept (world already initialized)");
    let w = s.weather.unwrap();
    assert!(w.raining && w.rain_time < 24_000 && w.rain_time > 0, "{w:?}");
    let day = s.clocks.unwrap().overworld_ticks().unwrap();
    assert!((13_000..13_000 + 20_000).contains(&day), "day clock {day}");
    let b = s.borders.iter().find(|b| b.0 == "minecraft:overworld").unwrap();
    assert_eq!((b.1.size, b.1.center_x), (500.0, 100.0));
}

#[test]
#[ignore = "needs Java and the user's server.jar"]
fn debug_world() {
    let d = fresh("debug");
    let o = NewWorldOptions { seed: SeedInput::Numeric(5), preset: WorldPreset::Debug, ..Default::default() };
    make(&d, &o);
    let r = run_server(&d, 25645, &[], &["seed"]);
    assert_clean(&r);
    let s = WorldSettings::load(&r.world).unwrap();
    assert!(s.world_gen.dimensions.is_debug());
    assert_eq!(s.level.game_type, GameType::Spectator, "setupDebugLevel");
    assert_eq!(s.level.spawn.pos, [0, 80, 0]);
}

#[test]
#[ignore = "needs Java and the user's server.jar"]
fn feature_pack_enables_minecart_rule() {
    let d = fresh("minecart");
    let o = NewWorldOptions {
        seed: SeedInput::Numeric(3),
        data_packs: Some(DataPackConfig {
            enabled: vec!["vanilla".into(), "minecart_improvements".into()],
            disabled: vec!["redstone_experiments".into(), "trade_rebalance".into()],
        }),
        game_rules: vec![("max_minecart_speed".into(), RuleValue::Int(30))],
        ..Default::default()
    };
    make(&d, &o);
    let r = run_server(&d, 25646, &[], &["gamerule max_minecart_speed"]);
    assert_clean(&r);
    has(&r, "max_minecart_speed is currently set to 30");
    let s = WorldSettings::load(&r.world).unwrap();
    assert!(s.level.enabled_features.contains(&"minecraft:minecart_improvements".to_string()));
    assert_eq!(s.game_rules.get_int("max_minecart_speed"), Some(30));
}

#[test]
#[ignore = "needs Java and the user's server.jar"]
fn random_and_extreme_seeds() {
    let d = fresh("random");
    let o = NewWorldOptions { seed: SeedInput::Random, ..Default::default() };
    let c = make(&d, &o);
    let c2 = create_new_world(&fresh("random2").join("world"), &o, None).unwrap();
    assert_ne!(c.seed, c2.seed);
    let r = run_server(&d, 25647, &[], &["seed"]);
    assert_clean(&r);
    has(&r, &format!("Seed: [{}]", c.seed));
    let d = fresh("minseed");
    let o = NewWorldOptions { seed: SeedInput::Numeric(i64::MIN), preset: WorldPreset::Flat, ..Default::default() };
    make(&d, &o);
    let r = run_server(&d, 25648, &[], &["seed"]);
    assert_clean(&r);
    has(&r, "Seed: [-9223372036854775808]");
}

// ---- data packs and feature flags: our prediction of the effective configuration must equal
// ---- what the official server writes to level.dat after it started the world.

fn vanilla_source() -> std::sync::Arc<dyn mc_registry::ResourceSource> {
    std::sync::Arc::new(mc_registry::DirSource::new(repo().join("reference/generated")))
}

fn write_pack(dir: &Path, name: &str, features: Option<&str>) {
    let p = dir.join("world/datapacks").join(name);
    std::fs::create_dir_all(&p).unwrap();
    let feat = features.map(|f| format!(r#","features":{{"enabled":["{f}"]}}"#)).unwrap_or_default();
    std::fs::write(p.join("pack.mcmeta"), format!(r#"{{"pack":{{"description":"t","min_format":121,"max_format":121}}{feat}}}"#)).unwrap();
}

/// Predict the server's start-up configuration for the world in `dir`, run the server, and compare.
fn check_pack_config(dir: &Path, port: u16, init: bool, props: &[&str]) -> LevelSettings {
    let mut predicted = if init { LevelSettings::default() } else { LevelData::read(dir.join("world")).unwrap().settings().unwrap() };
    if init {
        // server.properties initial-enabled-packs / initial-disabled-packs
        let get = |k: &str| {
            props
                .iter()
                .find_map(|p| p.strip_prefix(k))
                .map(|v| v.split(',').filter(|s| !s.is_empty()).map(str::to_string).collect::<Vec<_>>())
        };
        predicted.data_packs = DataPackConfig {
            enabled: get("initial-enabled-packs=").unwrap_or(vec!["vanilla".into()]),
            disabled: get("initial-disabled-packs=").unwrap_or_default(),
        };
        predicted.enabled_features = default_features();
    }
    predicted.configure_packs(vanilla_source(), &dir.join("world"), init).unwrap();
    let r = run_server(dir, port, props, &["seed"]);
    assert_clean(&r);
    let actual = LevelData::read(dir.join("world")).unwrap().settings().unwrap();
    assert_eq!(actual.data_packs, predicted.data_packs, "DataPacks\n{}", r.log);
    assert_eq!(actual.enabled_features, predicted.enabled_features, "enabled_features");
    actual
}

#[test]
#[ignore = "needs Java and the user's server.jar"]
fn packs_new_world_initial_selection() {
    let d = fresh("packs-init");
    let a = check_pack_config(&d, 25649, true, &["initial-enabled-packs=vanilla,trade_rebalance", "initial-disabled-packs="]);
    assert_eq!(a.data_packs.enabled, ["vanilla", "trade_rebalance"]);
    assert_eq!(a.enabled_features, ["minecraft:vanilla", "minecraft:trade_rebalance"]);
    assert_eq!(a.data_packs.disabled, ["minecart_improvements", "redstone_experiments"]);
}

#[test]
#[ignore = "needs Java and the user's server.jar"]
fn packs_forced_by_enabled_features() {
    let d = fresh("packs-forced");
    let o = NewWorldOptions {
        seed: SeedInput::Numeric(1),
        data_packs: Some(DataPackConfig {
            enabled: vec!["vanilla".into()],
            disabled: vec!["minecart_improvements".into(), "redstone_experiments".into(), "trade_rebalance".into()],
        }),
        enabled_features: Some(vec!["minecraft:vanilla".into(), "minecraft:minecart_improvements".into()]),
        ..Default::default()
    };
    make(&d, &o);
    let a = check_pack_config(&d, 25650, false, &[]);
    assert!(a.data_packs.enabled.contains(&"minecart_improvements".to_string()), "feature pack forced on");
}

#[test]
#[ignore = "needs Java and the user's server.jar"]
fn packs_disabled_when_features_missing() {
    let d = fresh("packs-missing");
    let o = NewWorldOptions {
        seed: SeedInput::Numeric(1),
        data_packs: Some(DataPackConfig {
            enabled: vec!["vanilla".into(), "trade_rebalance".into()],
            disabled: vec!["minecart_improvements".into(), "redstone_experiments".into()],
        }),
        enabled_features: Some(vec!["minecraft:vanilla".into()]),
        ..Default::default()
    };
    make(&d, &o);
    let a = check_pack_config(&d, 25651, false, &[]);
    assert_eq!(a.data_packs.enabled, ["vanilla"], "trade_rebalance dropped: its feature is not enabled");
    assert!(a.data_packs.disabled.contains(&"trade_rebalance".to_string()));
}

#[test]
#[ignore = "needs Java and the user's server.jar"]
fn packs_new_world_datapacks_auto_added_only_if_features_allow() {
    let d = fresh("packs-world");
    make(&d, &NewWorldOptions { seed: SeedInput::Numeric(1), ..Default::default() });
    write_pack(&d, "okpack", None);
    write_pack(&d, "featpack", Some("minecraft:trade_rebalance"));
    let a = check_pack_config(&d, 25652, false, &[]);
    assert!(a.data_packs.enabled.contains(&"file/okpack".to_string()));
    assert!(a.data_packs.disabled.contains(&"file/featpack".to_string()), "needs a feature the world lacks");
    assert!(!a.data_packs.enabled.contains(&"file/featpack".to_string()));
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (p, name) = (e.path(), e.file_name());
        if name == "session.lock" {
            continue;
        }
        if e.file_type().unwrap().is_dir() {
            copy_dir(&p, &to.join(name));
        } else {
            std::fs::copy(&p, to.join(name)).unwrap();
        }
    }
}

#[test]
#[ignore = "needs Java, the user's server.jar and run/storage2/poiworld (tools/poi_gen.sh)"]
fn poi_rewritten_by_typed_api_is_loaded_by_official_server() {
    let src = repo().join("run/storage2/poiworld/world");
    if !src.exists() {
        eprintln!("skipped: no poiworld");
        return;
    }
    let d = fresh("poi-rewrite");
    copy_dir(&src, &d.join("world"));
    let world = d.join("world");
    let before = PoiStorage::open(&src, "minecraft:overworld", false).unwrap();
    let chunks = before.chunks().unwrap();
    let originals: Vec<_> = chunks.iter().map(|(x, z)| before.read(*x, *z).unwrap().unwrap()).collect();
    // rewrite every POI chunk through the typed API into a fresh poi folder
    let poi = world.join("dimensions/minecraft/overworld/poi");
    std::fs::remove_dir_all(&poi).unwrap();
    std::fs::create_dir_all(&poi).unwrap();
    let st = PoiStorage::open(&world, "minecraft:overworld", true).unwrap();
    for ((x, z), c) in chunks.iter().zip(&originals) {
        st.write(*x, *z, c).unwrap();
    }
    let r = run_server(&d, 25653, &[], &["seed"]);
    assert_clean(&r);
    has(&r, "Seed: [12345]");
    // after the server ran: every POI it kept is one we wrote; it may only repair stale records
    let after = PoiStorage::open(&world, "minecraft:overworld", false).unwrap();
    let mut total = 0usize;
    let mut removed = vec![];
    for ((x, z), orig) in chunks.iter().zip(&originals) {
        let now = after.read(*x, *z).unwrap();
        let now_records: std::collections::BTreeSet<_> =
            now.iter().flat_map(|c| c.records()).map(|r| (r.pos, r.poi_type.clone(), r.free_tickets)).collect();
        for rec in orig.records() {
            total += 1;
            if !now_records.contains(&(rec.pos, rec.poi_type.clone(), rec.free_tickets)) {
                removed.push((rec.pos, rec.poi_type.clone()));
            }
        }
        assert!(now_records.len() <= orig.record_count(), "server must not invent POIs");
    }
    eprintln!("{total} records written, {} removed by the server: {removed:?}", removed.len());
    assert!(removed.iter().all(|(p, t)| t == "minecraft:home" && p[1] == 64 && p[2] == 30), "{removed:?}");
}
