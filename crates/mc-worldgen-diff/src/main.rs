//! Compare uncompressed oracle dumps. Biome palettes are resolved by name.
use mc_nbt::{Compound, List, ReadLimits, Tag};
use std::{collections::BTreeMap, path::Path};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn error(s: &str) -> Box<dyn std::error::Error> {
    s.to_owned().into()
}
fn array<'a>(c: &'a Compound, key: &str, len: usize) -> Result<&'a [i32]> {
    match c.get(key) {
        Some(Tag::IntArray(v)) if v.len() == len => Ok(v),
        _ => Err(error(&format!("invalid {key}, expected {len} integers"))),
    }
}
fn integer(c: &Compound, key: &str) -> Result<i32> {
    match c.get(key) {
        Some(Tag::Int(v)) => Ok(*v),
        Some(Tag::Byte(v)) => Ok(i32::from(*v)),
        _ => Err(error(&format!("missing integer {key}"))),
    }
}
fn text<'a>(c: &'a Compound, key: &str) -> Result<&'a str> {
    match c.get(key) {
        Some(Tag::String(v)) => Ok(v),
        _ => Err(error(&format!("missing string {key}"))),
    }
}
struct Dump {
    root: Compound,
}
impl Dump {
    fn read(path: &Path) -> Result<Self> {
        if path.metadata()?.len() > 16 * 1024 * 1024 {
            return Err(error("dump exceeds 16 MiB"));
        }
        let data = std::fs::read(path)?;
        let (_, tag, used) = mc_nbt::read_named(
            &data,
            ReadLimits {
                max_depth: 32,
                max_bytes: 32 * 1024 * 1024,
            },
        )?;
        if used != data.len() {
            return Err(error("trailing data after NBT root"));
        }
        match tag {
            Tag::Compound(root) => Ok(Self { root }),
            _ => Err(error("root is not compound")),
        }
    }
    fn sections(&self) -> Result<BTreeMap<i32, &Compound>> {
        let Some(Tag::List(List::Compound(v))) = self.root.get("sections") else {
            return Err(error("missing sections"));
        };
        if v.len() > 256 {
            return Err(error("too many sections"));
        }
        let mut out = BTreeMap::new();
        for c in v {
            let y = integer(c, "Y")?;
            if out.insert(y, c).is_some() {
                return Err(error("duplicate section Y"));
            }
        }
        Ok(out)
    }
    fn names(&self) -> Result<&[String]> {
        match self.root.get("biome_names") {
            Some(Tag::List(List::String(v))) => Ok(v),
            _ => Err(error("missing biome_names")),
        }
    }
    fn maps(&self) -> Result<&Compound> {
        match self.root.get("heightmaps") {
            Some(Tag::Compound(v)) => Ok(v),
            _ => Err(error("missing heightmaps")),
        }
    }
}
#[derive(Default)]
struct Counts {
    equal: usize,
    total: usize,
}
impl Counts {
    fn compare<T: PartialEq + std::fmt::Debug>(
        &mut self,
        a: &[T],
        b: &[T],
        label: &str,
        position: impl Fn(usize) -> String,
    ) -> bool {
        let mut first = None;
        for (i, (x, y)) in a.iter().zip(b).enumerate() {
            self.total += 1;
            if x == y {
                self.equal += 1
            } else if first.is_none() {
                first = Some((i, x, y));
            }
        }
        if let Some((i, x, y)) = first {
            println!(
                "  {label}: first difference {}: {x:?} != {y:?}",
                position(i)
            );
            return false;
        }
        true
    }
    fn rate(&self) -> String {
        if self.total == 0 {
            "n/a".into()
        } else {
            format!(
                "{:.6}% ({}/{})",
                self.equal as f64 * 100. / self.total as f64,
                self.equal,
                self.total
            )
        }
    }
}
fn compare(a: &Dump, b: &Dump, label: &str, counts: &mut [Counts; 3]) -> Result<bool> {
    let (x, z) = (integer(&a.root, "xPos")?, integer(&a.root, "zPos")?);
    if (x, z) != (integer(&b.root, "xPos")?, integer(&b.root, "zPos")?) {
        return Err(error("chunk coordinates differ"));
    }
    let before = counts.each_ref().map(|c| (c.equal, c.total));
    let mut same = true;
    for k in ["DataVersion", "Status"] {
        if a.root.get(k) != b.root.get(k) {
            println!("{label}: {k} differs");
            same = false
        }
    }
    let (sa, sb) = (a.sections()?, b.sections()?);
    if sa.keys().ne(sb.keys()) {
        return Err(error("section sets differ"));
    }
    let (na, nb) = (a.names()?, b.names()?);
    for (y, ca) in sa {
        let cb = sb[&y];
        let aa = array(ca, "block_states", 4096)?;
        let bb = array(cb, "block_states", 4096)?;
        let mut local = Counts::default();
        same &= local.compare(aa, bb, &format!("{label} section {y} blocks"), |i| {
            format!(
                "({},{},{})",
                i64::from(x) * 16 + (i % 16) as i64,
                i64::from(y) * 16 + (i / 256) as i64,
                i64::from(z) * 16 + (i / 16 % 16) as i64
            )
        });
        counts[0].equal += local.equal;
        counts[0].total += local.total;
        let resolve = |c: &Compound, names: &[String]| -> Result<Vec<String>> {
            array(c, "biomes", 64)?
                .iter()
                .map(|i| {
                    usize::try_from(*i)
                        .ok()
                        .and_then(|i| names.get(i))
                        .cloned()
                        .ok_or_else(|| error("biome palette index out of bounds"))
                })
                .collect()
        };
        let (ba, bb) = (resolve(ca, na)?, resolve(cb, nb)?);
        let mut bio = Counts::default();
        same &= bio.compare(&ba, &bb, &format!("{label} section {y} biomes"), |i| {
            format!(
                "quart ({},{},{})",
                i64::from(x) * 4 + (i % 4) as i64,
                i64::from(y) * 4 + (i / 16) as i64,
                i64::from(z) * 4 + (i / 4 % 4) as i64
            )
        });
        println!(
            "{label} section {y}: blocks {} biomes {}",
            local.rate(),
            bio.rate()
        );
        counts[1].equal += bio.equal;
        counts[1].total += bio.total;
    }
    let (ma, mb) = (a.maps()?, b.maps()?);
    if ma.len() != mb.len() || ma.keys().any(|k| !mb.contains_key(k)) {
        return Err(error("heightmap sets differ"));
    }
    for k in ma.keys() {
        same &= counts[2].compare(
            array(ma, k, 256)?,
            array(mb, k, 256)?,
            &format!("{label} {k}"),
            |i| {
                format!(
                    "({},{})",
                    i64::from(x) * 16 + (i % 16) as i64,
                    i64::from(z) * 16 + (i / 16) as i64
                )
            },
        );
    }
    // Ensure malformed metadata is rejected even if equally malformed in both inputs.
    let _ = text(&a.root, "Status")?;
    let rates: Vec<_> = counts
        .iter()
        .zip(before)
        .map(|(c, (equal, total))| {
            Counts {
                equal: c.equal - equal,
                total: c.total - total,
            }
            .rate()
        })
        .collect();
    println!(
        "{label}: blocks {} biomes {} heightmaps {}",
        rates[0], rates[1], rates[2]
    );
    Ok(same)
}
fn files(path: &Path) -> Result<BTreeMap<String, std::path::PathBuf>> {
    let mut out = BTreeMap::new();
    for entry in std::fs::read_dir(path)? {
        let p = entry?.path();
        if let Some(n) = p.file_name().and_then(|s| s.to_str())
            && n.starts_with("c.")
            && n.ends_with(".nbt")
        {
            out.insert(n.to_owned(), p);
        }
        if out.len() > 4096 {
            return Err(error("too many chunks"));
        }
    }
    if out.is_empty() {
        return Err(error("no chunk dumps"));
    }
    Ok(out)
}
fn run() -> Result<bool> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 2 {
        return Err(error("usage: mc-worldgen-diff ORACLE_DIR RUST_DIR"));
    }
    let (a, b) = (files(Path::new(&args[0]))?, files(Path::new(&args[1]))?);
    if a.keys().ne(b.keys()) {
        return Err(error("chunk file sets differ"));
    }
    let mut counts = [Counts::default(), Counts::default(), Counts::default()];
    let mut same = true;
    for (name, path) in a {
        same &= compare(
            &Dump::read(&path)?,
            &Dump::read(&b[&name])?,
            &name,
            &mut counts,
        )?;
    }
    println!(
        "kind\texact match\nblocks\t{}\nbiomes\t{}\nheightmaps\t{}",
        counts[0].rate(),
        counts[1].rate(),
        counts[2].rate()
    );
    Ok(same)
}
fn main() {
    match run() {
        Ok(true) => (),
        Ok(false) => std::process::exit(1),
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(2)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn dump(names: Vec<&str>, id: i32) -> Dump {
        let mut c = Compound::new();
        c.insert("Y".into(), Tag::Byte(0));
        c.insert("block_states".into(), Tag::IntArray(vec![0; 4096]));
        c.insert("biomes".into(), Tag::IntArray(vec![id; 64]));
        let mut root = Compound::new();
        root.insert("sections".into(), Tag::List(List::Compound(vec![c])));
        root.insert(
            "biome_names".into(),
            Tag::List(List::String(names.into_iter().map(str::to_owned).collect())),
        );
        for k in ["xPos", "zPos", "DataVersion"] {
            root.insert(k.into(), Tag::Int(0));
        }
        root.insert("Status".into(), Tag::String("full".into()));
        root.insert("heightmaps".into(), Tag::Compound(Compound::new()));
        Dump { root }
    }
    #[test]
    fn biome_palette_remap() {
        assert!(
            compare(
                &dump(vec!["plains"], 0),
                &dump(vec!["forest", "plains"], 1),
                "test",
                &mut Default::default()
            )
            .unwrap()
        )
    }
    #[test]
    fn bad_palette_is_error() {
        assert!(
            compare(
                &dump(vec!["plains"], 2),
                &dump(vec!["plains"], 0),
                "test",
                &mut Default::default()
            )
            .is_err()
        )
    }
    fn section(root: &mut Compound) -> &mut Compound {
        let Some(Tag::List(List::Compound(v))) = root.get_mut("sections") else {
            panic!("sections")
        };
        &mut v[0]
    }
    #[test]
    fn block_status_and_heightmap_mutations_detected() {
        let base = dump(vec!["plains"], 0);
        let mut block = dump(vec!["plains"], 0);
        let Some(Tag::IntArray(b)) = section(&mut block.root).get_mut("block_states") else {
            panic!("blocks")
        };
        b[4095] = 1;
        assert!(!compare(&base, &block, "t", &mut Default::default()).unwrap());
        let mut status = dump(vec!["plains"], 0);
        status
            .root
            .insert("Status".into(), Tag::String("minecraft:features".into()));
        assert!(!compare(&base, &status, "t", &mut Default::default()).unwrap());
        let (mut a, mut b) = (dump(vec!["plains"], 0), dump(vec!["plains"], 0));
        for (d, h) in [(&mut a, 0), (&mut b, 1)] {
            let mut m = Compound::new();
            m.insert("WORLD_SURFACE".into(), Tag::IntArray(vec![h; 256]));
            d.root.insert("heightmaps".into(), Tag::Compound(m));
        }
        let mut counts: [Counts; 3] = Default::default();
        assert!(!compare(&a, &b, "t", &mut counts).unwrap());
        assert_eq!((counts[2].equal, counts[2].total), (0, 256));
        // Mismatched heightmap or section sets are incompatible inputs, not silent passes.
        assert!(compare(&a, &base, "t", &mut Default::default()).is_err());
        let mut moved = dump(vec!["plains"], 0);
        section(&mut moved.root).insert("Y".into(), Tag::Byte(1));
        assert!(compare(&base, &moved, "t", &mut Default::default()).is_err());
    }
    #[test]
    fn difference_detected() {
        assert!(
            !compare(
                &dump(vec!["plains"], 0),
                &dump(vec!["forest"], 0),
                "test",
                &mut Default::default()
            )
            .unwrap()
        )
    }
}
