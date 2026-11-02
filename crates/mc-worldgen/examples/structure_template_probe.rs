//! Print a structure template's size, palette count, block count and jigsaws.
//! `cargo run -p mc-worldgen --release --example structure_template_probe -- minecraft:ancient_city/city_center/city_center_1`

mod structure_common;

use mc_worldgen::structure::geom::{BlockPos, Rotation};

fn main() {
    let name = std::env::args().nth(1).unwrap_or_else(|| "minecraft:ancient_city/city_center/city_center_1".into());
    let src = structure_common::source();
    let reg = mc_worldgen::structure::StructureRegistry::load(src.clone()).unwrap_or_else(|e| panic!("{}", e.0));
    println!(
        "raw bytes: {:?}",
        src.read(&format!("data/minecraft/structure/{}.nbt", name.trim_start_matches("minecraft:"))).map(|b| b.len())
    );
    let t = reg.templates.get(&name);
    println!(
        "{} size {:?} palettes {} blocks {} entities {}",
        t.name,
        t.size,
        t.palettes.len(),
        t.palettes.first().map(|p| p.blocks.len()).unwrap_or(0),
        t.entities.len()
    );
    let mut hist = std::collections::BTreeMap::<String, usize>::new();
    for b in t.palettes.first().map(|p| p.blocks.as_slice()).unwrap_or(&[]) {
        *hist.entry(b.state.block().name().to_string()).or_default() += 1;
    }
    for (k, v) in &hist {
        println!("  {v:5} {k}");
    }
    for j in t.jigsaws(BlockPos::ZERO, Rotation::None) {
        println!(
            "  {:?} {} name={:?} pool={} target={} prio={}/{}",
            j.pos, j.state, j.name, j.pool, j.target, j.placement_priority, j.selection_priority
        );
    }
}
