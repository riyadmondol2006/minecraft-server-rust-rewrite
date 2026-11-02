//! Differential tests against data produced by the official 26.3 server.
//!
//! These tests FAIL (they never pass vacuously) when the reference data is missing; create it
//! with `crates/mc-light/tools/make_reference.sh` (needs server.jar + Java 25, ~15 minutes).
mod support;

use std::collections::HashMap;
use std::path::PathBuf;

use mc_light::props::{opposite, table, use_shape_for_light_occlusion};
use mc_light::LightLayer;
use mc_world::ChunkPos;
use support::*;

/// The user's Mojang data (`reference/generated`, from tools/extract-data.sh) is never shipped, so
/// CI machines do not have it: skip there. Where it exists, missing light dumps are a FAILURE
/// (see `reference`), never a vacuous pass.
fn have_vanilla() -> bool {
    let ok = repo_root().join("reference/generated").exists();
    if !ok {
        eprintln!("skipping: no Mojang reference data (reference/generated) on this machine");
    }
    ok
}

fn reference(rel: &str) -> PathBuf {
    let p = repo_root().join("run/light").join(rel);
    assert!(
        p.exists(),
        "reference data missing: {} — run crates/mc-light/tools/make_reference.sh",
        p.display()
    );
    p
}

fn assert_exact(name: &str, st: &Stats, min_chunks: usize) {
    for d in &st.first_diffs {
        eprintln!("{name}: {d}");
    }
    assert!(st.chunks >= min_chunks, "{name}: only {} chunks compared", st.chunks);
    assert_eq!(st.chunks_exact, st.chunks, "{name}: {} of {} chunks differ", st.chunks - st.chunks_exact, st.chunks);
    assert_eq!(st.nibbles_equal, st.nibbles, "{name}");
}

/// Per-state dampening, emission, `useShapeForLightOcclusion`, `isEmptyShape`, the six face
/// occlusion shapes and `Shapes.faceShapeOccludes` for every pair of faces vanilla can meet.
#[test]
fn light_properties_match_vanilla_oracle() {
    if !have_vanilla() {
        return;
    }
    let dir = reference("props");
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).expect(f);
    let t = table();
    // java face id → rects (as [u0, v0, u1, v1] per face axis, filled in from a state using it)
    let java_faces: HashMap<usize, String> = read("faces.tsv")
        .lines()
        .map(|l| {
            let (id, k) = l.split_once('\t').unwrap();
            (id.parse().unwrap(), k.to_owned())
        })
        .collect();
    let mut rep: HashMap<(usize, usize), u16> = HashMap::new(); // (dir, java face) → our face
    let rows = read("light_props.tsv");
    let mut n = 0;
    for line in rows.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let id: u16 = f[0].parse().unwrap();
        let s = mc_data::BlockState(id);
        let p = t.get(s);
        assert_eq!(use_shape_for_light_occlusion(s), f[1] == "1", "use_shape {id}");
        assert_eq!(s.physical().can_occlude, f[2] == "1", "can_occlude {id}");
        assert_eq!(p.dampening as u32, f[3].parse::<u32>().unwrap(), "dampening {id}");
        assert_eq!(p.emission as u32, f[4].parse::<u32>().unwrap(), "emission {id}");
        assert_eq!(p.empty_shape(), f[5] == "1", "empty_shape {id}");
        for dir in 0..6 {
            let jf: usize = f[6 + dir].parse().unwrap();
            let ours = p.faces[dir];
            // same java face in the same direction ⇒ same coverage (compare via occlusion
            // against every other face later); record one representative
            let prev = *rep.entry((dir, jf)).or_insert(ours);
            assert!(
                face_equal(t, prev, ours),
                "state {id} dir {dir}: face differs from another state with java face {jf} ({})",
                java_faces[&jf]
            );
            assert_eq!(coverage(t.face_rects(ours)), java_coverage(&java_faces[&jf], dir), "state {id} dir {dir}: {}", java_faces[&jf]);
        }
        n += 1;
    }
    assert_eq!(n, mc_data::BlockState::COUNT);
    let mut pairs = 0;
    for line in read("occludes.tsv").lines() {
        let f: Vec<usize> = line.split('\t').map(|x| x.parse().unwrap()).collect();
        let (dir, a, b, want) = (f[0], f[1], f[2], f[3] == 1);
        let fa = rep[&(dir, a)];
        let fb = rep[&(opposite(dir), b)];
        assert_eq!(t.face_occludes(fa, fb), want, "dir {dir} faces {} / {}", java_faces[&a], java_faces[&b]);
        pairs += 1;
    }
    assert!(pairs > 1000, "only {pairs} face pairs");
}

/// Covered cells of a face on a 32×32 grid (all vanilla coordinates are multiples of 1/16).
fn coverage(rects: &[[f64; 4]]) -> Vec<bool> {
    let mut out = vec![false; 32 * 32];
    for r in rects {
        for c in r {
            assert_eq!((c * 16.0).fract(), 0.0, "coordinate {c} not on the 1/16 grid");
        }
        for (i, cell) in out.iter_mut().enumerate() {
            let (u, v) = (((i % 32) as f64 + 0.5) / 32.0, ((i / 32) as f64 + 0.5) / 32.0);
            *cell |= r[0] <= u && u < r[2] && r[1] <= v && v < r[3];
        }
    }
    out
}

/// Coverage of a vanilla face shape (`E:` empty, `B:` full block, `S:` slice boxes in x, y, z).
fn java_coverage(key: &str, dir: usize) -> Vec<bool> {
    let (kind, boxes) = key.split_at(2);
    if kind == "B:" {
        return vec![true; 32 * 32];
    }
    let (u, v) = match dir {
        0 | 1 => (0, 2),
        2 | 3 => (0, 1),
        _ => (1, 2),
    };
    let rects: Vec<[f64; 4]> = boxes
        .split(';')
        .filter(|b| !b.is_empty())
        .map(|b| {
            let c: Vec<f64> = b.split(',').map(|x| x.parse().unwrap()).collect();
            [c[u], c[v], c[u + 3], c[v + 3]]
        })
        .collect();
    coverage(&rects)
}

fn face_equal(t: &mc_light::props::LightTable, a: u16, b: u16) -> bool {
    a == b || (0..t.face_count() as u16).all(|c| t.face_occludes(a, c) == t.face_occludes(b, c))
}

/// mcrs relights vanilla worlds from scratch exactly like the official server relights them
/// after `--eraseCache` (values and saved form, every lit chunk incl. the loaded border).
#[test]
fn relight_matches_vanilla_relit_worlds() {
    if !have_vanilla() {
        return;
    }
    for (world, dims, min) in [
        ("vanilla/normal-a-relit", vec![OVERWORLD, NETHER, END], [1400, 380, 600]),
        ("vanilla/amplified-relit", vec![OVERWORLD, NETHER], [780, 140, 0]),
    ] {
        let w = reference(world);
        for (i, dim) in dims.into_iter().enumerate() {
            let chunks = load_dimension(&w, dim);
            let (engine, _, _) = relight(&chunks, dim);
            let st = compare_all(&engine, &chunks, &final_chunks(&chunks, 0), dim.has_sky);
            assert_exact(&format!("{world} {}", dim.name), &st, min[i]);
            assert_eq!(st.sections_exact_saved_form, st.sections, "{world} {}: saved form", dim.name);
        }
    }
}

#[cfg(feature = "parallel")]
#[test]
fn parallel_relight_matches_vanilla() {
    if !have_vanilla() {
        return;
    }
    let w = reference("vanilla/normal-a-relit");
    let chunks = load_dimension(&w, OVERWORLD);
    let getter = Getter(&chunks);
    let mut keys: Vec<ChunkPos> = chunks.keys().copied().collect();
    keys.sort_by_key(|p| (p.x, p.z));
    let mut e = mc_light::LevelLight::new(OVERWORLD.min_y, OVERWORLD.height, true);
    let init: Vec<_> = keys
        .iter()
        .map(|p| &chunks[p])
        .filter(|c| c.status >= mc_world::ChunkStatus::InitializeLight)
        .map(|c| (&c.chunk, false))
        .collect();
    e.initialize_light(&init, &getter);
    let lit: Vec<_> = keys.iter().filter(|p| is_lit(&chunks[p])).map(|p| (*p, false)).collect();
    let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();
    pool.install(|| e.light_chunks_parallel(&lit, &getter));
    let st = compare_all(&e, &chunks, &final_chunks(&chunks, 0), true);
    assert_exact("parallel normal-a", &st, 1400);
    assert_eq!(st.sections_exact_saved_form, st.sections);
}

/// Block changes made on the official server (console /setblock and /fill: torches, holes,
/// glowstone and lava in caves, shafts into caves, roofs, slabs, stairs, leaves, glass, sea
/// lanterns, floating platforms over empty sections, a platform built and removed again)
/// replayed through the vanilla load path + `block_changed`: identical light.
#[test]
fn incremental_updates_match_vanilla() {
    if !have_vanilla() {
        return;
    }
    let base_dir = reference("vanilla/normal-a-relit");
    for post in ["vanilla/normal-a-cmds", "vanilla/normal-a-sky", "vanilla/normal-a-quirk"] {
        let post_dir = reference(post);
        let mut base = load_dimension(&base_dir, OVERWORLD);
        let post = load_dimension(&post_dir, OVERWORLD);
        let mut engine = load_path(&base, OVERWORLD);
        let changes = block_diff(&base, &post);
        assert!(changes.len() > 50, "{}: only {} block changes", post_dir.display(), changes.len());
        for c in &changes {
            apply_change(&mut engine, &mut base, c);
        }
        engine.run_updates(&Getter(&base));
        let st = compare_all(&engine, &post, &final_chunks(&post, 1), true);
        assert_exact(&post_dir.display().to_string(), &st, 1200);
    }
}

/// Vanilla is path-dependent for a bottom slab floating over an all-air section: the
/// incremental `ChunkSkyLightSources.update` treats its full bottom face as the sky edge,
/// `fillFrom` (fresh lighting) skips it. mcrs reproduces both paths.
#[test]
fn slab_over_empty_section_matches_both_vanilla_paths() {
    if !have_vanilla() {
        return;
    }
    let (x, y, z) = (100, 159, -100);
    let base_dir = reference("vanilla/normal-a-relit");
    let incremental = load_dimension(&reference("vanilla/normal-a-quirk"), OVERWORLD);
    let fresh = load_dimension(&reference("vanilla/normal-a-quirk-relit"), OVERWORLD);
    let at = |w: &HashMap<ChunkPos, VChunk>| {
        let a = &w[&ChunkPos::new(x >> 4, z >> 4)].sky[&(y >> 4)];
        let i = (((y & 15) << 8) | ((z & 15) << 4) | (x & 15)) as usize;
        (a[i >> 1] >> ((i & 1) * 4)) & 15
    };
    assert_eq!((at(&incremental), at(&fresh)), (14, 15), "vanilla's two paths");
    // mcrs, incremental path
    let mut base = load_dimension(&base_dir, OVERWORLD);
    let mut engine = load_path(&base, OVERWORLD);
    for c in &block_diff(&base, &incremental) {
        apply_change(&mut engine, &mut base, c);
    }
    engine.run_updates(&Getter(&base));
    assert_eq!(engine.light_value(LightLayer::Sky, x, y, z), 14);
    // mcrs, fresh path
    let (fresh_engine, _, _) = relight(&fresh, OVERWORLD);
    assert_eq!(fresh_engine.light_value(LightLayer::Sky, x, y, z), 15);
    let st = compare_all(&fresh_engine, &fresh, &final_chunks(&fresh, 0), true);
    assert_exact("quirk relit", &st, 1400);
}
