//! Differential check of mc-datafix against the official 26.3 server.
//!
//!   diffworld regions <original-world> <vanilla-upgraded-world> [patterns]
//!       every chunk / entity chunk / POI chunk of the original world, upgraded by mc-datafix,
//!       compared with the record the official server wrote with `--forceUpgrade`.
//!   diffworld jobs <original-world> <workdir>
//!       writes DatafixOracle jobs (player files, level.dat Data, saved data) to <workdir>.
//!   diffworld oracle <original-world> <workdir>
//!       compares mc-datafix with the oracle outputs of `jobs`.
//!   diffworld dump <region-file> <x> <z> [upgrade <dimension>]
//!       prints a record (optionally upgraded) as SNBT.

#[allow(dead_code)]
#[path = "common/diff.rs"]
mod diff;
#[allow(dead_code)]
#[path = "common/region.rs"]
mod region;

use diff::Stats;
use mc_datafix::{ChunkContext, DataKind, SavedData, Value, upgrade};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const DIMS: [(&str, &str); 3] = [("minecraft:overworld", ""), ("minecraft:the_nether", "DIM-1"), ("minecraft:the_end", "DIM1")];

fn orig_dir(world: &Path, dim: &str, legacy: &str, kind: &str) -> PathBuf {
    let modern = world.join("dimensions/minecraft").join(dim.trim_start_matches("minecraft:")).join(kind);
    if modern.exists() {
        return modern;
    }
    if legacy.is_empty() { world.join(kind) } else { world.join(legacy).join(kind) }
}

fn upgraded_dir(world: &Path, dim: &str, kind: &str) -> PathBuf {
    world.join("dimensions/minecraft").join(dim.trim_start_matches("minecraft:")).join(kind)
}

fn load_region_records(dir: &Path) -> BTreeMap<(String, usize, usize), mc_nbt::Compound> {
    let mut out = BTreeMap::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("mca") {
            continue;
        }
        let Ok(r) = region::Region::open(&p) else { continue };
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        for (x, z) in r.chunks() {
            if let Ok(Some(bytes)) = r.read(x, z)
                && let Ok(c) = region::read_nbt(&bytes)
            {
                out.insert((name.clone(), x, z), c);
            }
        }
    }
    out
}

fn kind_for(kind: &str, dim: &str) -> DataKind {
    match kind {
        "region" => DataKind::Chunk(ChunkContext::new(dim, Some("minecraft:noise"))),
        "entities" => DataKind::Entities,
        _ => DataKind::Poi,
    }
}

fn regions(orig: &Path, up: &Path, patterns: usize) {
    let mut all: BTreeMap<String, Stats> = BTreeMap::new();
    for (dim, legacy) in DIMS {
        for kind in ["region", "entities", "poi"] {
            let a = load_region_records(&orig_dir(orig, dim, legacy, kind));
            let b = load_region_records(&upgraded_dir(up, dim, kind));
            let st = all.entry(kind.to_owned()).or_default();
            for ((file, x, z), rec) in a {
                let from = mc_datafix::data_version(&rec).unwrap_or(-1);
                let ours =
                    upgrade(kind_for(kind, dim), rec, from).map(|c| Value::Compound(Value::from_compound(c))).map_err(|e| e.to_string());
                let van = b.get(&(file.clone(), x, z)).map(|c| Value::Compound(Value::from_compound(c.clone())));
                st.record(ours, van.as_ref(), &format!("{dim} {kind}/{file} ({x},{z})"));
            }
        }
    }
    for (k, st) in &all {
        st.print(k, patterns);
    }
}

struct Job {
    reference: &'static str,
    kind: DataKind,
    source: PathBuf,
    /// for level.dat: the record is the `Data` compound
    level: bool,
}

fn jobs_for(orig: &Path) -> Vec<Job> {
    let mut jobs = Vec::new();
    for dir in ["playerdata", "players/data"] {
        if let Ok(rd) = std::fs::read_dir(orig.join(dir)) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().and_then(|x| x.to_str()) == Some("dat") {
                    jobs.push(Job { reference: "PLAYER", kind: DataKind::Player, source: p, level: false });
                }
            }
        }
    }
    jobs.push(Job { reference: "LEVEL", kind: DataKind::Level, source: orig.join("level.dat"), level: true });
    for (dir, reference, kind) in [
        ("stats", "STATS", DataKind::Stats),
        ("players/stats", "STATS", DataKind::Stats),
        ("advancements", "ADVANCEMENTS", DataKind::Advancements),
        ("players/advancements", "ADVANCEMENTS", DataKind::Advancements),
    ] {
        if let Ok(rd) = std::fs::read_dir(orig.join(dir)) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().and_then(|x| x.to_str()) == Some("json") {
                    jobs.push(Job { reference, kind: kind.clone(), source: p, level: false });
                }
            }
        }
    }
    let mut data_dirs = vec![orig.join("data")];
    for (dim, legacy) in DIMS {
        if !legacy.is_empty() {
            data_dirs.push(orig.join(legacy).join("data"));
        }
        data_dirs.push(orig.join("dimensions/minecraft").join(dim.trim_start_matches("minecraft:")).join("data"));
    }
    // 26.x layout: data/<namespace>/<path>.dat
    for d in &data_dirs {
        let Ok(rd) = std::fs::read_dir(d) else { continue };
        for ns in rd.flatten().filter(|e| e.path().is_dir()) {
            let ns_name = ns.file_name().to_string_lossy().to_string();
            let mut stack = vec![ns.path()];
            while let Some(dir) = stack.pop() {
                let Ok(rd2) = std::fs::read_dir(&dir) else { continue };
                for e in rd2.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        stack.push(p);
                        continue;
                    }
                    if p.extension().and_then(|x| x.to_str()) != Some("dat") {
                        continue;
                    }
                    let rel = p.strip_prefix(ns.path()).unwrap().with_extension("").to_string_lossy().replace('\\', "/");
                    if let Some(sd) = SavedData::from_path(&ns_name, &rel) {
                        jobs.push(Job { reference: saved_ref(sd), kind: DataKind::SavedData(sd), source: p, level: false });
                    }
                }
            }
        }
    }
    for d in data_dirs {
        if let Ok(rd) = std::fs::read_dir(&d) {
            for e in rd.flatten() {
                let p = e.path();
                let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_owned();
                if p.extension().and_then(|x| x.to_str()) != Some("dat") {
                    continue;
                }
                if let Some(sd) = SavedData::from_legacy_file_name(&stem) {
                    jobs.push(Job { reference: saved_ref(sd), kind: DataKind::SavedData(sd), source: p, level: false });
                }
            }
        }
    }
    jobs
}

fn saved_ref(s: SavedData) -> &'static str {
    use SavedData::*;
    match s {
        CommandStorage => "SAVED_DATA_COMMAND_STORAGE",
        CustomBossEvents => "SAVED_DATA_CUSTOM_BOSS_EVENTS",
        EnderDragonFight => "SAVED_DATA_ENDER_DRAGON_FIGHT",
        GameRules => "SAVED_DATA_GAME_RULES",
        Tickets => "SAVED_DATA_TICKETS",
        MapData => "SAVED_DATA_MAP_DATA",
        MapIndex => "SAVED_DATA_MAP_INDEX",
        Raids => "SAVED_DATA_RAIDS",
        RandomSequences => "SAVED_DATA_RANDOM_SEQUENCES",
        ScheduledEvents => "SAVED_DATA_SCHEDULED_EVENTS",
        Scoreboard => "SAVED_DATA_SCOREBOARD",
        Stopwatches => "SAVED_DATA_STOPWATCHES",
        StructureFeatureIndices => "SAVED_DATA_STRUCTURE_FEATURE_INDICES",
        WanderingTrader => "SAVED_DATA_WANDERING_TRADER",
        Weather => "SAVED_DATA_WEATHER",
        WorldBorder => "SAVED_DATA_WORLD_BORDER",
        WorldClocks => "SAVED_DATA_WORLD_CLOCKS",
        WorldGenSettings => "SAVED_DATA_WORLD_GEN_SETTINGS",
    }
}

fn is_json(j: &Job) -> bool {
    matches!(j.kind, DataKind::Stats | DataKind::Advancements)
}

/// Key-order-insensitive canonical JSON text.
fn json_canon(j: &mc_datafix::text::Json) -> String {
    mc_datafix::text::to_stable_string(j)
}

/// The record handed to the fixer, and its DataVersion.
fn job_input(j: &Job) -> Option<(mc_nbt::Compound, i32)> {
    let root = region::read_nbt_file(&j.source).ok()?;
    if j.level {
        let data = root.get("Data")?.as_compound()?.clone();
        let v = data.get("DataVersion").and_then(|v| v.as_i32()).unwrap_or(-1);
        return Some((data, v));
    }
    let v = root.get("DataVersion").and_then(|v| v.as_i32()).unwrap_or(-1);
    let mut rec = root;
    if matches!(j.kind, DataKind::SavedData(_)) {
        rec.shift_remove("DataVersion");
    }
    Some((rec, v))
}

fn write_jobs(orig: &Path, work: &Path) {
    std::fs::create_dir_all(work.join("in")).unwrap();
    std::fs::create_dir_all(work.join("out")).unwrap();
    let work = &std::fs::canonicalize(work).unwrap();
    let mut lines = String::new();
    for (i, j) in jobs_for(orig).iter().enumerate() {
        if is_json(j) {
            let text = std::fs::read_to_string(&j.source).unwrap();
            let v = mc_datafix::text::parse_strict(&text).map(|r| mc_datafix::json_data_version(&r)).unwrap_or(-1);
            let inp = work.join("in").join(format!("{i}.json"));
            std::fs::write(&inp, text).unwrap();
            lines.push_str(&format!(
                "{}\t{}\t{}\t{}\n",
                j.reference,
                v,
                inp.display(),
                work.join("out").join(format!("{i}.json")).display()
            ));
            continue;
        }
        let Some((rec, v)) = job_input(j) else { continue };
        let inp = work.join("in").join(format!("{i}.nbt"));
        region::write_nbt_file(&inp, &rec).unwrap();
        lines.push_str(&format!("{}\t{}\t{}\t{}\n", j.reference, v, inp.display(), work.join("out").join(format!("{i}.nbt")).display()));
    }
    std::fs::write(work.join("jobs.txt"), lines).unwrap();
}

fn compare_oracle(orig: &Path, work: &Path, patterns: usize) {
    let mut all: BTreeMap<String, Stats> = BTreeMap::new();
    for (i, j) in jobs_for(orig).iter().enumerate() {
        if is_json(j) {
            // compare JSON trees: bool vs number is checked through the stable string form
            let strip = |mut x: mc_datafix::text::Json| {
                if let mc_datafix::text::Json::Object(m) = &mut x {
                    m.retain(|(k, _)| k != "DataVersion");
                }
                x
            };
            let van = std::fs::read_to_string(work.join("out").join(format!("{i}.json")))
                .ok()
                .and_then(|t| mc_datafix::text::parse_strict(&t).ok())
                .map(strip);
            let ours = mc_datafix::upgrade_json(j.kind.clone(), &std::fs::read_to_string(&j.source).unwrap())
                .map(strip)
                .map_err(|e| e.to_string());
            let to_v = |x: &mc_datafix::text::Json| mc_datafix::text::json_to_value(x).unwrap();
            let ours_v = match (&ours, &van) {
                (Ok(o), Some(v)) if to_v(o).same(&to_v(v)) && json_canon(o) != json_canon(v) => {
                    Err("same values, different JSON types".to_owned())
                }
                (Ok(o), _) => Ok(to_v(o)),
                (Err(e), _) => Err(e.clone()),
            };
            all.entry(format!("{:?}", j.kind)).or_default().record(
                ours_v,
                van.as_ref().map(to_v).as_ref(),
                &j.source.display().to_string(),
            );
            continue;
        }
        let Some((rec, v)) = job_input(j) else { continue };
        let out = work.join("out").join(format!("{i}.nbt"));
        let mut van = region::read_nbt_file(&out).ok().map(|c| Value::Compound(Value::from_compound(c)));
        let mut ours = upgrade(j.kind.clone(), rec, v).map(|c| Value::Compound(Value::from_compound(c))).map_err(|e| e.to_string());
        // DataVersion is set by the vanilla caller, not the fixer
        if let Some(van) = &mut van {
            van.remove("DataVersion");
        }
        if let Ok(o) = &mut ours {
            o.remove("DataVersion");
        }
        let name = match &j.kind {
            DataKind::SavedData(s) => format!("saved_data/{s:?}"),
            k => format!("{k:?}"),
        };
        all.entry(name).or_default().record(ours, van.as_ref(), &j.source.display().to_string());
    }
    for (k, st) in &all {
        st.print(k, patterns);
    }
}

/// Every region record through the oracle (DATAFIX_TO honoured) and mc-datafix.
fn oracle_regions(orig: &Path, work: &Path, patterns: usize, only: Option<&str>) {
    use std::io::Write;
    let to: i32 = std::env::var("DATAFIX_TO").ok().and_then(|s| s.parse().ok()).unwrap_or(mc_datafix::CURRENT_VERSION);
    let _ = std::fs::remove_dir_all(work);
    std::fs::create_dir_all(work).unwrap();
    let work = std::fs::canonicalize(work).unwrap();
    let mut records = Vec::new();
    let mut jobs = String::new();
    for (dim, legacy) in DIMS {
        for kind in ["region", "entities", "poi"] {
            if only.is_some_and(|o| o != kind) {
                continue;
            }
            for ((file, x, z), rec) in load_region_records(&orig_dir(orig, dim, legacy, kind)) {
                let i = records.len();
                let inp = work.join(format!("{i}.in"));
                region::write_nbt_file(&inp, &rec).unwrap();
                let from = mc_datafix::data_version(&rec).unwrap_or(-1);
                let reference = match kind {
                    "region" => "CHUNK",
                    "entities" => "ENTITY_CHUNK",
                    _ => "POI_CHUNK",
                };
                jobs.push_str(&format!("{reference}\t{from}\t{}\t{}", inp.display(), work.join(format!("{i}.out")).display()));
                if kind == "region" {
                    jobs.push_str(&format!("\t{dim}\tminecraft:noise"));
                }
                jobs.push('\n');
                records.push((kind, dim, format!("{dim} {kind}/{file} ({x},{z})"), rec, from));
            }
        }
    }
    let oracle = Path::new(env!("CARGO_MANIFEST_DIR")).join("oracle/oracle.sh");
    let mut child = std::process::Command::new(oracle)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(jobs.as_bytes()).unwrap();
    child.wait().unwrap();
    let mut all: BTreeMap<String, Stats> = BTreeMap::new();
    for (i, (kind, dim, ctx, rec, from)) in records.into_iter().enumerate() {
        let mut van = region::read_nbt_file(&work.join(format!("{i}.out"))).ok().map(|c| Value::Compound(Value::from_compound(c)));
        let mut ours = mc_datafix::upgrade_to(kind_for(kind, dim), rec, from, to)
            .map(|c| Value::Compound(Value::from_compound(c)))
            .map_err(|e| e.to_string());
        if let Some(v) = &mut van {
            v.remove("DataVersion");
        }
        if let Ok(o) = &mut ours {
            o.remove("DataVersion");
        }
        all.entry(kind.to_owned()).or_default().record(ours, van.as_ref(), &ctx);
    }
    for (k, st) in &all {
        st.print(k, patterns);
    }
    let _ = std::fs::remove_dir_all(&work);
}

fn dump(file: &Path, x: usize, z: usize, up: Option<&str>) {
    let r = region::Region::open(file).unwrap();
    let rec = region::read_nbt(&r.read(x & 31, z & 31).unwrap().unwrap()).unwrap();
    let out = match up {
        Some(dim) => {
            let kind = if file.to_string_lossy().contains("/entities/") {
                DataKind::Entities
            } else if file.to_string_lossy().contains("/poi/") {
                DataKind::Poi
            } else {
                DataKind::Chunk(ChunkContext::new(dim, Some("minecraft:noise")))
            };
            let v = mc_datafix::data_version(&rec).unwrap_or(-1);
            upgrade(kind, rec, v).unwrap()
        }
        None => rec,
    };
    println!("{}", mc_nbt::to_snbt(&mc_nbt::Tag::Compound(out)));
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let pats = |i: usize| a.get(i).and_then(|s| s.parse().ok()).unwrap_or(40);
    match a.get(1).map(String::as_str) {
        Some("regions") => regions(Path::new(&a[2]), Path::new(&a[3]), pats(4)),
        Some("jobs") => write_jobs(Path::new(&a[2]), Path::new(&a[3])),
        Some("oracle-regions") => oracle_regions(Path::new(&a[2]), Path::new(&a[3]), pats(4), a.get(5).map(String::as_str)),
        Some("oracle") => compare_oracle(Path::new(&a[2]), Path::new(&a[3]), pats(4)),
        Some("dump") => dump(Path::new(&a[2]), a[3].parse().unwrap(), a[4].parse().unwrap(), a.get(6).map(String::as_str)),
        _ => eprintln!("usage: see source"),
    }
}
