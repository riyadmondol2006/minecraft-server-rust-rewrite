use mc_anvil::{Compression, RegionFile};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let p = std::path::PathBuf::from(std::env::args().nth(1).expect("region path"));
    let mut region = RegionFile::open(&p, true)?;
    if std::env::args().nth(2).as_deref() == Some("read") {
        let data = region.read(0, 0)?.unwrap();
        assert_eq!(
            data,
            (0..100000).map(|i| (i % 251) as u8).collect::<Vec<_>>()
        );
        println!("Java LZ4Block decoded correctly");
    } else {
        region.write(
            0,
            0,
            &(0..100000).map(|i| (i % 251) as u8).collect::<Vec<_>>(),
            Compression::Lz4,
        )?;
    }
    Ok(())
}
