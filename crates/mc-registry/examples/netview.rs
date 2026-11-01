//! `netview <netdump-dir> <registry-file-stem> [entry-substring]` prints vanilla's network NBT as SNBT.
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let bytes = std::fs::read(format!("{}/{}.bin", a[1], a[2])).unwrap();
    let mut p = 0;
    while p < bytes.len() {
        let n = u16::from_be_bytes([bytes[p], bytes[p + 1]]) as usize;
        let id = std::str::from_utf8(&bytes[p + 2..p + 2 + n]).unwrap().to_string();
        p += 2 + n;
        let len = u32::from_be_bytes(bytes[p..p + 4].try_into().unwrap()) as usize;
        p += 4;
        let (tag, _) = mc_nbt::read_network(&bytes[p..p + len], mc_nbt::ReadLimits::NETWORK).unwrap();
        p += len;
        if a.get(3).is_none_or(|s| id.contains(s.as_str())) {
            println!("{id}\n  {}", mc_nbt::to_snbt(&tag.unwrap()));
        }
    }
}
