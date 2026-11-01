//! RNG / hashing / noise values produced by the vanilla 26.3 classes (see
//! `run/worldgen/java/WgOracle.java vectors`), compared bit-for-bit.

use std::collections::HashMap;

use mc_worldgen::hash::sha256;
use mc_worldgen::noise::{NormalNoiseDef, Normalization, PerlinNoise, SimplexNoise, SmearedPerlinNoise};
use mc_worldgen::random::{mix_stafford13, LegacyRandom, RandomSource, Seed128, XoroshiroRandom};
use mc_worldgen::volume::DensityVolume;

fn vectors() -> HashMap<String, String> {
    include_str!("data/java_vectors.txt")
        .lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn v<T: std::str::FromStr>(m: &HashMap<String, String>, k: &str) -> T
where
    T::Err: std::fmt::Debug,
{
    m.get(k).unwrap_or_else(|| panic!("missing vector {k}")).parse().unwrap()
}

fn fbits(m: &HashMap<String, String>, k: &str) -> u32 {
    v::<i32>(m, k) as u32
}

fn list(m: &HashMap<String, String>, k: &str) -> Vec<u32> {
    m[k].split(',').filter(|s| !s.is_empty()).map(|s| s.parse::<i32>().unwrap() as u32).collect()
}

const PTS: [[f64; 3]; 5] = [[0.0, 0.0, 0.0], [1.5, -2.25, 3.75], [-123.456, 78.9, 1000.125], [1e7, -3e7, 5.5], [0.5, 64.0, -0.5]];

#[test]
fn legacy_random() {
    let m = vectors();
    let mut r = LegacyRandom::new(42);
    assert_eq!(r.next_int(), v::<i32>(&m, "legacy42.nextInt"));
    assert_eq!(r.next_int_bound(10), v::<i32>(&m, "legacy42.nextInt10"));
    assert_eq!(r.next_int_bound(100), v::<i32>(&m, "legacy42.nextInt100"));
    assert_eq!(r.next_int_bound(64), v::<i32>(&m, "legacy42.nextInt64"));
    assert_eq!(r.next_long(), v::<i64>(&m, "legacy42.nextLong"));
    assert_eq!(r.next_double().to_bits() as i64, v::<i64>(&m, "legacy42.nextDouble"));
    assert_eq!(r.next_float().to_bits(), fbits(&m, "legacy42.nextFloat"));
    assert_eq!(r.next_gaussian().to_bits() as i64, v::<i64>(&m, "legacy42.nextGaussian"));
    assert_eq!(r.next_bool(), v::<bool>(&m, "legacy42.nextBoolean"));
}

#[test]
fn xoroshiro_random() {
    let m = vectors();
    let mut r = XoroshiroRandom::new(12345);
    let longs: Vec<i64> = m["xoro12345.nextLong8"].split(',').filter(|s| !s.is_empty()).map(|s| s.parse().unwrap()).collect();
    for l in longs {
        assert_eq!(r.next_long(), l);
    }
    assert_eq!(r.next_int_bound(7), v::<i32>(&m, "xoro12345.nextInt7"));
    assert_eq!(r.next_int_bound(1000), v::<i32>(&m, "xoro12345.nextInt1000"));
    assert_eq!(r.next_int_bound(256), v::<i32>(&m, "xoro12345.nextInt256"));
    assert_eq!(r.next_int(), v::<i32>(&m, "xoro12345.nextInt"));
    assert_eq!(r.next_double().to_bits() as i64, v::<i64>(&m, "xoro12345.nextDouble"));
    assert_eq!(r.next_float().to_bits(), fbits(&m, "xoro12345.nextFloat"));
    assert_eq!(r.next_gaussian().to_bits() as i64, v::<i64>(&m, "xoro12345.nextGaussian"));
}

#[test]
fn seeding_and_positional() {
    let m = vectors();
    let s = Seed128::from_hash_of("minecraft:temperature");
    assert_eq!(format!("{},{}", s.lo, s.hi), m["md5.temperature"]);
    let s = Seed128::from_hash_of("octave_-10");
    assert_eq!(format!("{},{}", s.lo, s.hi), m["md5.octave-10"]);
    assert_eq!(mix_stafford13(12345), v::<i64>(&m, "mix.12345"));
    let pf = XoroshiroRandom::new(-4172144997902289642).fork_positional();
    assert_eq!(pf.at(100, -20, -300).next_long(), v::<i64>(&m, "pos.at"));
    assert_eq!(pf.from_hash_of("minecraft:aquifer").next_long(), v::<i64>(&m, "pos.fromHash"));
    let lpf = LegacyRandom::new(777).fork_positional();
    assert_eq!(lpf.at(-5, 70, 9).next_long(), v::<i64>(&m, "lpos.at"));
    assert_eq!(lpf.from_hash_of("minecraft:aquifer").next_long(), v::<i64>(&m, "lpos.fromHash"));
    assert_eq!(mc_worldgen::mth::get_seed(12, -64, -77777), v::<i64>(&m, "getSeed"));
}

#[test]
fn biome_zoom_seed() {
    let m = vectors();
    for (seed, key) in [(0i64, "obfuscate.0"), (12345, "obfuscate.12345"), (-1, "obfuscate.-1")] {
        let h = sha256(&seed.to_le_bytes());
        assert_eq!(i64::from_le_bytes(h[0..8].try_into().unwrap()), v::<i64>(&m, key));
    }
}

#[test]
fn java_round() {
    let m = vectors();
    let r = mc_worldgen::mth::round_f;
    assert_eq!(format!("{},{},{}", r(-2.5), r(2.5), r(0.49999997)), m["round"]);
}

fn test_volume() -> DensityVolume {
    DensityVolume::new(3, 5, 2, -7, -64, 1000, 4, 8, 4)
}

#[test]
fn perlin_noise() {
    let m = vectors();
    let n = PerlinNoise::new(&mut RandomSource::Xoroshiro(XoroshiroRandom::new(1)));
    for (i, p) in PTS.iter().enumerate() {
        assert_eq!(n.get(p[0], p[1], p[2]).to_bits(), fbits(&m, &format!("perlin.get.{i}")), "get {i}");
        assert_eq!(n.get2(p[0], p[2]).to_bits(), fbits(&m, &format!("perlin.get2.{i}")), "get2 {i}");
    }
    let vol = test_volume();
    let mut buf = vec![0f32; vol.size()];
    n.add_to_volume(&mut buf, &vol, 0.37, 0.66, 1.5);
    assert_eq!(buf.iter().map(|f| f.to_bits()).collect::<Vec<_>>(), list(&m, "perlin.vol"));
}

#[test]
fn smeared_perlin_noise() {
    let m = vectors();
    let n = SmearedPerlinNoise::new(&mut RandomSource::Xoroshiro(XoroshiroRandom::new(2)), 3.7);
    for (i, p) in PTS.iter().enumerate() {
        assert_eq!(n.get(p[0], p[1], p[2]).to_bits(), fbits(&m, &format!("smeared.get.{i}")), "get {i}");
    }
    let vol = test_volume();
    let mut buf = vec![0f32; vol.size()];
    n.add_to_volume(&mut buf, &vol, 0.37, 0.66, 1.5);
    assert_eq!(buf.iter().map(|f| f.to_bits()).collect::<Vec<_>>(), list(&m, "smeared.vol"));
}

#[test]
fn simplex_noise() {
    let m = vectors();
    let n = SimplexNoise::new(&mut RandomSource::Legacy(LegacyRandom::new(3)));
    for (i, p) in PTS.iter().enumerate() {
        assert_eq!(n.get(p[0], p[1], p[2]).to_bits(), fbits(&m, &format!("simplex.get.{i}")), "get {i}");
        assert_eq!(n.get2(p[0], p[2]).to_bits(), fbits(&m, &format!("simplex.get2.{i}")), "get2 {i}");
    }
    let vol = test_volume();
    let mut buf = vec![0f32; vol.size()];
    mc_worldgen::noise::Noise::Simplex(Box::new(n)).add_to_volume(&mut buf, &vol, 0.37, 0.66, 1.5);
    assert_eq!(buf.iter().map(|f| f.to_bits()).collect::<Vec<_>>(), list(&m, "simplex.vol"));
}

#[test]
fn normal_noise() {
    let m = vectors();
    let def = NormalNoiseDef::new(1.2453007926713473, -10, 6, Normalization::Enabled, vec![1.5, 0.0, 1.0, 0.0, 0.0, 0.0]).unwrap();
    assert_eq!(def.range().max.to_bits(), fbits(&m, "normal.range"));
    let n = def.create(&mut RandomSource::Xoroshiro(XoroshiroRandom::new(99))).unwrap();
    for (i, p) in PTS.iter().enumerate() {
        assert_eq!(n.get(p[0], p[1], p[2]).to_bits(), fbits(&m, &format!("normal.get.{i}")), "get {i}");
    }
    let vol = test_volume();
    let mut buf = vec![0f32; vol.size()];
    n.add_to_volume(&mut buf, &vol, 0.37, 0.66, 1.0);
    assert_eq!(buf.iter().map(|f| f.to_bits()).collect::<Vec<_>>(), list(&m, "normal.vol"));
}

#[test]
fn legacy_nether_noise() {
    let m = vectors();
    let def = NormalNoiseDef::new(0.9494731054427981, -7, 2, Normalization::Enabled, vec![]).unwrap();
    let n = def.create_for_legacy_nether_biome(&mut RandomSource::Legacy(LegacyRandom::new(5))).unwrap();
    for (i, p) in PTS.iter().enumerate() {
        assert_eq!(n.get(p[0], p[1], p[2]).to_bits(), fbits(&m, &format!("legacynether.get.{i}")), "get {i}");
    }
}

#[test]
fn double_stream_sum() {
    let m = vectors();
    let s = mc_worldgen::mth::java_double_sum([1.5 * 0.1, 0.3, 1e-17, 0.7, 1.1]);
    assert_eq!(s.to_bits() as i64, v::<i64>(&m, "dsum"));
    let s = mc_worldgen::mth::java_double_sum([0.3333333333333333, 0.16666666666666666, 0.08333333333333333]);
    assert_eq!(s.to_bits() as i64, v::<i64>(&m, "dsum2"));
}
