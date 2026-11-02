//! `BlockState.updateShape` (`feature::shape::update_shape`, the dispatch every worldgen caller
//! uses) against vanilla's own `updateShape` on a real `ServerLevel`: `WgPipeline` `updateshape`
//! trials in a void world (`oracle/updateshape_void.txt`, output
//! `run/worldgen-finish/dumps/updateshape/updateshape.bin`). Each trial = a centre state (85 % from
//! blocks whose class overrides `updateShape`), its six neighbours (palette, other states of the
//! same block, random states, air) and one direction; the resulting state and the block / water /
//! lava ticks scheduled at the centre must match. Blocks whose override is explicitly not ported
//! (they log `unimplemented: updateShape <Class>`) are counted separately.

#[path = "../examples/common/features_common.rs"]
mod features_common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mc_data::BlockState;
use mc_world::ChunkPos;
use mc_worldgen::feature::blocks::Dir;
use mc_worldgen::proto::ProtoChunk;
use mc_worldgen::region::WorldGenRegion;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Classes whose `updateShape` override is not ported (documented in the README).
const NOT_PORTED: [&str; 7] =
    ["NoteBlock", "RepeaterBlock", "NetherPortalBlock", "ChorusFlowerBlock", "ChorusPlantBlock", "PitcherCropBlock", "ConcretePowderBlock"];

fn not_ported(s: BlockState) -> bool {
    let name = s.block().name().trim_start_matches("minecraft:");
    mc_worldgen::feature::block_classes::BLOCK_CLASSES
        .iter()
        .find(|(n, _)| *n == name)
        .is_some_and(|(_, chain)| chain.split(' ').any(|w| NOT_PORTED.contains(&w) || w == "CopperChestBlock"))
}

#[test]
fn update_shape_matches_vanilla() {
    let r = root();
    let generated = r.join("reference/generated");
    if !generated.exists() || !r.join("server.jar").exists() {
        eprintln!("skipping: Mojang reference data missing (not available in CI)");
        return;
    }
    let path = r.join("run/worldgen-finish/dumps/updateshape/updateshape.bin");
    let data = std::fs::read(&path).unwrap_or_else(|_| {
        panic!("{} missing: run oracle.sh pipeline 12345 <out> crates/mc-worldgen/oracle/updateshape_void.txt void", path.display())
    });
    let src = features_common::data_source(&generated);
    let g = features_common::pipeline_generator(&src, "minecraft:overworld", 12345, false);
    let mut chunks: Vec<ProtoChunk> =
        (-1..=1).flat_map(|dz| (-1..=1).map(move |dx| (dx, dz))).map(|(dx, dz)| g.new_proto(ChunkPos::new(dx, dz))).collect();
    let mut it = chunks.iter_mut();
    let refs: [&mut ProtoChunk; 9] = std::array::from_fn(|_| it.next().unwrap());
    let mut region = WorldGenRegion::new(&g.core, refs);
    let rd = |b: &[u8], o: usize, n: usize| -> i64 {
        let mut v = 0i64;
        for i in 0..n {
            v = (v << 8) | b[o + i] as i64;
        }
        v
    };
    const REC: usize = 30;
    assert!(data.len().is_multiple_of(REC) && data.len() / REC >= 20_000, "bad trial file ({} bytes)", data.len());
    let (mut n, mut exact, mut skipped) = (0, 0, 0);
    let mut by_block: BTreeMap<String, (u32, u32)> = BTreeMap::new();
    let mut first = Vec::new();
    for rec in data.as_chunks::<REC>().0 {
        let (x, y, z) = (rd(rec, 0, 4) as i32, rd(rec, 4, 4) as i32, rd(rec, 8, 4) as i32);
        let s = BlockState(rd(rec, 12, 2) as u16);
        let d = Dir::ALL[rec[14] as usize];
        let ns: Vec<BlockState> = (0..6).map(|i| BlockState(rd(rec, 15 + 2 * i, 2) as u16)).collect();
        let want = BlockState(rd(rec, 27, 2) as u16);
        let want_ticks = rec[29];
        // UPDATE_KNOWN_SHAPE: no post-processing marks (vanilla flags 816)
        region.set_block(x, y, z, s, 16 | 4);
        for (i, dd) in Dir::ALL.iter().enumerate() {
            let (dx, dy, dz) = dd.step();
            region.set_block(x + dx, y + dy, z + dz, ns[i], 16 | 4);
        }
        let (dx, dy, dz) = d.step();
        let npos = (x + dx, y + dy, z + dz);
        let got = mc_worldgen::feature::shape::update_shape(&mut region, s, (x, y, z), d, npos, ns[d as usize]);
        let chunk = region.chunk(x, z).unwrap();
        let ticks = (chunk.block_ticks.iter().any(|t| t.pos == (x, y, z) && t.kind == s.block().name()) as u8)
            | ((chunk.fluid_ticks.iter().any(|t| t.pos == (x, y, z) && t.kind == "minecraft:water") as u8) << 1)
            | ((chunk.fluid_ticks.iter().any(|t| t.pos == (x, y, z) && t.kind == "minecraft:lava") as u8) << 2);
        n += 1;
        let e = by_block.entry(s.block().name().to_string()).or_default();
        e.0 += 1;
        // GrowingPlantBodyBlock turning into its head draws the head's age from the level random
        // (`getStateForPlacement(level.getRandom())`), unrelated between the oracle's ServerLevel
        // and a decoration region: compare without the age.
        let random_age = want.block() != s.block() && want.get("age").is_some() && got.block() == want.block() && got.get("age").is_some();
        let same = if random_age { got.with("age", "0") == want.with("age", "0") } else { got == want };
        if same && ticks == want_ticks {
            exact += 1;
        } else if not_ported(s) {
            skipped += 1;
        } else {
            e.1 += 1;
            if first.len() < 25 {
                let env: Vec<String> = ns.iter().map(|n| n.to_string()).collect();
                first.push(format!("{s} {d:?} neighbours(D,U,N,S,W,E)={env:?}: rust {got} ticks {ticks} java {want} ticks {want_ticks}"));
            }
        }
    }
    let bad: Vec<(&String, &(u32, u32))> = by_block.iter().filter(|(_, v)| v.1 > 0).collect();
    eprintln!(
        "{n} trials over {} blocks: {exact} exact, {skipped} differ in documented unported classes, {} differ elsewhere",
        by_block.len(),
        n - exact - skipped
    );
    for (b, (t, d)) in &bad {
        eprintln!("  {b}: {d} / {t} differ");
    }
    assert!(first.is_empty(), "updateShape differs:\n{}", first.join("\n"));
}
