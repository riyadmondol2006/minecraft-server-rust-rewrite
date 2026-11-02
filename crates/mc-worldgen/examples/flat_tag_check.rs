//! Compare the 26.3 heightmap tags with mc-data per-state properties (debug aid).
use mc_data::{Block, BlockState};
use mc_registry::DirSource;
use mc_worldgen::density::parse::Loader;
use mc_worldgen::tags::BlockSet;

fn main() {
    let src = DirSource::new("reference/generated");
    let loader = Loader::new(&src);
    let motion = BlockSet::load(&loader, "minecraft:blocks_motion_in_heightmap").unwrap();
    let no_leaves = BlockSet::load(&loader, "minecraft:blocks_motion_in_heightmap_no_leaves").unwrap();
    let (mut bad, mut bad_nl) = (Vec::new(), 0);
    for i in 0..BlockState::COUNT {
        let s = BlockState(i as u16);
        let b = s.block();
        let guess = s.physical().solid && b.name() != "minecraft:cobweb" && b.name() != "minecraft:bamboo_sapling";
        if guess != motion.contains(b) {
            bad.push(format!("{s} tag={} solid={}", motion.contains(b), s.physical().solid));
        }
        if no_leaves.contains(b) != (motion.contains(b) && !b.name().ends_with("_leaves")) {
            bad_nl += 1;
        }
    }
    let _ = Block::COUNT;
    println!("{} states differ from solid&&!cobweb&&!bamboo_sapling; {bad_nl} differ for no_leaves", bad.len());
    let mut blocks: Vec<String> = bad.iter().map(|l| l.split('[').next().unwrap().split(' ').next().unwrap().to_string()).collect();
    blocks.dedup();
    println!("{:?}", &blocks[..blocks.len().min(80)]);
}
