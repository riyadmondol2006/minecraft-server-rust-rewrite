//! Structure starts (every piece, bounding box and piece NBT field) and concentric-ring
//! positions must equal vanilla for 3 seeds x 3 dimensions over 256x256 chunks each
//! (`crates/mc-worldgen/oracle/struct_oracle.sh campaign`).

#[path = "../examples/structure_common/mod.rs"]
mod structure_common;

use mc_nbt::Tag;
use mc_worldgen::structure::StructureRegistry;
use structure_common::*;

#[test]
fn starts_and_rings_match_vanilla() {
    if !root().join("reference/generated").exists() || !root().join("server.jar").exists() {
        eprintln!("skipping: Mojang reference data missing (not available in CI)");
        return;
    }
    let campaign = std::fs::read_to_string(root().join("crates/mc-worldgen/oracle/struct_campaign.txt")).expect("campaign list");
    let src = source();
    let reg = StructureRegistry::load(src.clone()).unwrap_or_else(|e| panic!("{}", e.0));
    let mut failures = Vec::new();
    let (mut starts, mut pieces, mut rings, mut round_trips) = (0usize, 0usize, 0usize, 0usize);
    for line in campaign.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')) {
        let f: Vec<&str> = line.split_whitespace().collect();
        let (dim, seed, name) = (f[0], f[1].parse::<i64>().unwrap(), f[6]);
        let c = |i: usize| f[i].parse::<i32>().unwrap();
        let path = root().join("run/worldgen-structures/starts").join(format!("{name}.nbt"));
        assert!(path.exists(), "{} missing: run crates/mc-worldgen/oracle/struct_oracle.sh campaign", path.display());
        let java = read_gz_nbt(&path);
        let sg = generator(&src, &reg, dim, seed);
        let stats = compare_starts(&sg, &java, c(2), c(3), c(4), c(5), 4);
        let t = stats.total();
        starts += t[0];
        pieces += stats.pieces_matched;
        if t[1] + t[2] + t[3] != 0 || stats.pieces_matched != stats.pieces_total {
            failures.push(format!("{name}:\n{}{}", stats.report(), stats.first_diffs.join("\n")));
        }
        // NBT round trip: vanilla start NBT -> load -> save must give vanilla's NBT back
        if let Some(Tag::List(l)) = java.get("starts") {
            for vc in l.as_compounds() {
                let id = vc.get("id").and_then(|t| t.as_str()).unwrap_or("?");
                match mc_worldgen::structure::nbt::start_from_nbt(&sg, vc) {
                    None => failures.push(format!("{name}: {id} did not load")),
                    Some(st) => {
                        let back = mc_worldgen::structure::nbt::start_to_nbt(&sg, &st);
                        if mc_worldgen::structure::nbt::canonical(&Tag::Compound(back))
                            != mc_worldgen::structure::nbt::canonical(&Tag::Compound(vc.clone()))
                        {
                            failures.push(format!(
                                "{name}: {id} at {:?},{:?} changed in an NBT round trip",
                                vc.get("ChunkX"),
                                vc.get("ChunkZ")
                            ));
                        }
                        round_trips += 1;
                    }
                }
            }
        }
        // concentric rings (strongholds): every position, in order
        if let Some(Tag::List(l)) = java.get("rings") {
            let mut by_set: std::collections::BTreeMap<String, Vec<(i32, i32)>> = Default::default();
            for r in l.as_compounds() {
                let set = r.get("set").and_then(|t| t.as_str()).unwrap_or("").to_string();
                let g = |k: &str| r.get(k).and_then(|t| t.as_i32()).unwrap_or(0);
                by_set.entry(set).or_default().push((g("x"), g("z")));
            }
            for (set, want) in by_set {
                let idx = sg.reg.set_by_name[&set];
                let got: Vec<(i32, i32)> = sg.ring_positions(idx).unwrap_or(&[]).iter().map(|p| (p.x, p.z)).collect();
                if got != want {
                    failures.push(format!("{name}: ring positions of {set} differ (rust {} java {})", got.len(), want.len()));
                }
                rings += want.len();
            }
        }
    }
    assert!(
        starts > 7000 && pieces > 190_000 && rings >= 384 && round_trips > 7000,
        "campaign too small: {starts} starts, {pieces} pieces, {rings} ring positions, {round_trips} NBT round trips"
    );
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
