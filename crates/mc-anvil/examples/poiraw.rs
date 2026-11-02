//! `poiraw <poi-dir>`: print a few raw POI chunk records and statistics.
fn main() {
    let dir = std::env::args().nth(1).unwrap();
    let mut shown = 0;
    let (mut chunks, mut sections, mut records) = (0, 0, 0);
    let mut keys = std::collections::BTreeSet::new();
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        let mut r = mc_anvil::RegionFile::open_read_only(e.path()).unwrap();
        for slot in r.occupied_slots() {
            let (x, z) = ((slot & 31) as i32, (slot >> 5) as i32);
            let c = r.read_nbt(x, z).unwrap().unwrap();
            chunks += 1;
            for k in c.keys() {
                keys.insert(k.clone());
            }
            if let Some(mc_nbt::Tag::Compound(s)) = c.get("Sections") {
                sections += s.len();
                for (_, v) in s {
                    if let mc_nbt::Tag::Compound(sec) = v {
                        for k in sec.keys() {
                            keys.insert(format!("section.{k}"));
                        }
                        if let Some(mc_nbt::Tag::List(l)) = sec.get("Records") {
                            records += l.len();
                        }
                    }
                }
            }
            if shown < 2 && c.get("Sections").is_some_and(|s| s.as_compound().is_some_and(|s| !s.is_empty())) {
                println!("{}", mc_nbt::to_snbt(&mc_nbt::Tag::Compound(c)));
                shown += 1;
            }
        }
    }
    println!("chunks={chunks} sections={sections} records={records} keys={keys:?}");
}
