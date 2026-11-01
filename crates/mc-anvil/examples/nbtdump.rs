//! Dump a gzip NBT file as SNBT: `nbtdump file.dat`.
fn main() {
    let p = std::env::args().nth(1).expect("path");
    let c = mc_anvil::read_gzip_nbt(&p).unwrap();
    println!("{}", mc_nbt::to_snbt(&mc_nbt::Tag::Compound(c)));
}
