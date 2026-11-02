//! `netcmp <netdump-dir> [reference-data-dir] [registry-stem...]`: compares the Rust network
//! encoding of every vanilla entry with the Java dump and prints the match rate per registry.
use mc_registry::{DataRegistries, DirSource, PackStack, ResourceSource, netcodec};
use std::collections::BTreeMap;
use std::sync::Arc;

fn first_diff(a: &mc_nbt::Tag, b: &mc_nbt::Tag, path: &str) -> Option<String> {
    use mc_nbt::Tag::*;
    match (a, b) {
        (Compound(x), Compound(y)) => {
            for (k, v) in x {
                match y.get(k) {
                    None => return Some(format!("{path}/{k}: only in rust = {}", mc_nbt::to_snbt(v))),
                    Some(w) => {
                        if let Some(d) = first_diff(v, w, &format!("{path}/{k}")) {
                            return Some(d);
                        }
                    }
                }
            }
            y.keys().find(|k| !x.contains_key(*k)).map(|k| format!("{path}/{k}: only in java = {}", mc_nbt::to_snbt(&y[k])))
        }
        (List(x), List(y)) => {
            if x.len() != y.len() {
                return Some(format!("{path}: list len rust {} java {}", x.len(), y.len()));
            }
            for i in 0..x.len() {
                if let (Some(p), Some(q)) = (x.get(i), y.get(i))
                    && let Some(d) = first_diff(&p, &q, &format!("{path}[{i}]"))
                {
                    return Some(d);
                }
            }
            if x != y { Some(format!("{path}: list element types differ")) } else { None }
        }
        _ if a == b => None,
        _ => Some(format!("{path}: rust {} java {}", mc_nbt::to_snbt(a), mc_nbt::to_snbt(b))),
    }
}

pub fn read_dump(dir: &str, stem: &str) -> BTreeMap<String, mc_nbt::Tag> {
    let mut out = BTreeMap::new();
    let Ok(bytes) = std::fs::read(format!("{dir}/{stem}.bin")) else { return out };
    let mut p = 0;
    while p < bytes.len() {
        let n = u16::from_be_bytes([bytes[p], bytes[p + 1]]) as usize;
        let id = std::str::from_utf8(&bytes[p + 2..p + 2 + n]).unwrap().to_string();
        p += 2 + n;
        let len = u32::from_be_bytes(bytes[p..p + 4].try_into().unwrap()) as usize;
        p += 4;
        let (tag, _) = mc_nbt::read_network(&bytes[p..p + len], mc_nbt::ReadLimits::NETWORK).unwrap();
        p += len;
        out.insert(id, tag.unwrap());
    }
    out
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let root = a.get(2).cloned().unwrap_or_else(|| "reference/generated".into());
    let only: Vec<&String> = a.iter().skip(3).collect();
    // MCRS_EXTRA_PACK=<dir>: overlay a data pack (compare against `NetDump <out> <pack>`)
    let reg = match std::env::var("MCRS_EXTRA_PACK") {
        Ok(pack) => {
            let mut stack = PackStack::new(Arc::new(DirSource::new(root)));
            stack.push(Arc::new(DirSource::new(pack))).unwrap();
            DataRegistries::load(&stack as &dyn ResourceSource).unwrap()
        }
        Err(_) => DataRegistries::load(&DirSource::new(root)).unwrap(),
    };
    let (mut total, mut ok) = (0, 0);
    for r in mc_registry::SYNCHRONIZED_REGISTRIES {
        let stem = r.replace([':', '/'], "_");
        if !only.is_empty() && !only.iter().any(|o| **o == stem) {
            continue;
        }
        let dump = read_dump(&a[1], &stem);
        let Some(codec) = netcodec::network_codec(r) else {
            println!("{r}: NOT IMPLEMENTED ({} entries)", dump.len());
            total += dump.len();
            continue;
        };
        let (mut n, mut good) = (0, 0);
        for (id, expected) in &dump {
            n += 1;
            let json = reg.get_json(r, id).expect("json");
            match netcodec::encode(&codec, json) {
                Ok(t) if &t == expected => good += 1,
                Ok(t) => {
                    if n - good <= 6 {
                        println!("  MISMATCH {r} {id}: {}", first_diff(&t, expected, "").unwrap_or_else(|| "?".into()));
                    }
                }
                Err(e) => {
                    if n - good <= 6 {
                        println!("  ERROR {r} {id}: {}", e.0);
                    }
                }
            }
        }
        println!("{r}: {good}/{n}");
        total += n;
        ok += good;
    }
    println!("TOTAL {ok}/{total}");
}
