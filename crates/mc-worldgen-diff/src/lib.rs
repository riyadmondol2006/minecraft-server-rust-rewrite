//! Optional bridge for worldgen implementations. No Java dependency at runtime.
#[cfg(feature = "rust-generator")]
pub fn dump_generated(
    generator: &dyn mc_worldgen::ChunkGenerator,
    positions: &[mc_world::ChunkPos],
    biome_names: &[String],
    out: &std::path::Path,
) -> Result<(), Box<dyn std::error::Error>> {
    use mc_nbt::{Compound, List, Tag};
    if positions.len() > 4096 || biome_names.len() > 65536 {
        return Err("dump exceeds chunk/biome limits".into());
    }
    std::fs::create_dir_all(out)?;
    for &pos in positions {
        let chunk = generator.generate(pos);
        if chunk.sections.len() > 256 {
            return Err("too many sections".into());
        }
        let mut root = Compound::new();
        root.insert("DataVersion".into(), Tag::Int(mc_data::WORLD_VERSION));
        root.insert("Status".into(), Tag::String(chunk.status.name().into()));
        root.insert("xPos".into(), Tag::Int(pos.x));
        root.insert("zPos".into(), Tag::Int(pos.z));
        root.insert(
            "biome_names".into(),
            Tag::List(List::String(biome_names.to_vec())),
        );
        let mut sections = Vec::new();
        for (i, s) in chunk.sections.iter().enumerate() {
            let mut section = Compound::new();
            let y = i8::try_from(chunk.min_y.div_euclid(16) + i as i32)?;
            section.insert("Y".into(), Tag::Byte(y));
            section.insert(
                "block_states".into(),
                Tag::IntArray(
                    (0..4096)
                        .map(|j| i32::from(s.blocks.get_index(j)))
                        .collect(),
                ),
            );
            let biomes: Vec<i32> = (0..64).map(|j| i32::from(s.biomes.get_index(j))).collect();
            if biomes.iter().any(|&id| id as usize >= biome_names.len()) {
                return Err("biome id has no name".into());
            }
            section.insert("biomes".into(), Tag::IntArray(biomes));
            sections.push(section);
        }
        root.insert("sections".into(), Tag::List(List::Compound(sections)));
        let mut maps = Compound::new();
        for hm in &chunk.heightmaps {
            maps.insert(
                hm.kind.key().into(),
                Tag::IntArray(
                    hm.heights
                        .iter()
                        .map(|&h| i32::from(h) + chunk.min_y)
                        .collect(),
                ),
            );
        }
        root.insert("heightmaps".into(), Tag::Compound(maps));
        let mut bytes = Vec::new();
        mc_nbt::write_named(&mut bytes, "", &Tag::Compound(root));
        std::fs::write(out.join(format!("c.{}.{}.nbt", pos.x, pos.z)), bytes)?;
    }
    Ok(())
}
#[cfg(all(test, feature = "rust-generator"))]
mod tests {
    #[test]
    fn existing_flat_generator_bridge() {
        let path = std::env::temp_dir().join(format!("mcrs-flat-dump-{}", std::process::id()));
        let generator = mc_worldgen::flat::FlatGenerator::classic(0);
        super::dump_generated(
            &generator,
            &[mc_world::ChunkPos::new(-1, 2)],
            &["minecraft:plains".into()],
            &path,
        )
        .unwrap();
        let bytes = std::fs::read(path.join("c.-1.2.nbt")).unwrap();
        let (_, tag, used) = mc_nbt::read_named(&bytes, mc_nbt::ReadLimits::NETWORK).unwrap();
        assert_eq!(used, bytes.len());
        let mc_nbt::Tag::Compound(root) = tag else {
            panic!("compound")
        };
        assert_eq!(root["xPos"], mc_nbt::Tag::Int(-1));
        // Layout must match Oracle.java: section Y ascending from min_y/16, (y*16+z)*16+x block
        // order, absolute first-free-Y heightmaps (grass top at y=-61 -> -60).
        let mc_nbt::Tag::List(mc_nbt::List::Compound(sections)) = &root["sections"] else {
            panic!("sections")
        };
        assert_eq!(sections.len(), 24);
        assert_eq!(sections[0]["Y"], mc_nbt::Tag::Byte(-4));
        let mc_nbt::Tag::IntArray(blocks) = &sections[0]["block_states"] else {
            panic!("blocks")
        };
        let id = |n| i32::from(mc_data::BlockState::parse(n).unwrap().0);
        assert_eq!(blocks[0], id("bedrock"));
        assert_eq!(blocks[(3 * 16 + 15) * 16 + 15], id("grass_block"));
        assert_eq!(blocks[4 * 256], id("air"));
        let mc_nbt::Tag::Compound(maps) = &root["heightmaps"] else {
            panic!("heightmaps")
        };
        assert_eq!(maps["WORLD_SURFACE"], mc_nbt::Tag::IntArray(vec![-60; 256]));
        std::fs::remove_dir_all(path).unwrap();
    }
}
