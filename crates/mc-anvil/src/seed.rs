//! World seed handling: `WorldOptions.parseSeed`, `String.hashCode`, `RandomSource.create().nextLong()`.
use std::sync::atomic::{AtomicI64, Ordering};

/// Java `String.hashCode()` (UTF-16 code units, wrapping `31 * h + c`).
pub fn java_string_hash(s: &str) -> i32 {
    let mut h: i32 = 0;
    for unit in s.encode_utf16() {
        h = h.wrapping_mul(31).wrapping_add(unit as i32);
    }
    h
}

/// Code points of the `0` digit of every BMP decimal-digit run that Java 25's
/// `Character.digit(char, 10)` accepts (37 runs x 10 = 370 chars; enumerated from the JDK).
const JAVA_DIGIT_ZEROS: [u32; 37] = [
    0x0030, 0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6, 0x0D66,
    0x0DE6, 0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80, 0x1A90, 0x1B50,
    0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0, 0xFF10,
];

/// Java `Character.digit(char, 10)` for a UTF-16 code unit.
fn java_digit(u: u16) -> Option<i64> {
    let u = u32::from(u);
    JAVA_DIGIT_ZEROS.iter().find(|&&z| u >= z && u < z + 10).map(|&z| i64::from(u - z))
}

/// Java `Long.parseLong` (radix 10): optional `+`/`-`, at least one digit, no overflow. Digits are
/// any BMP decimal digit Java accepts (Arabic-Indic, Devanagari, full-width, ...), iterated per
/// UTF-16 unit like Java, so supplementary-plane digits are rejected exactly as vanilla does.
pub fn java_parse_long(s: &str) -> Option<i64> {
    let units: Vec<u16> = s.encode_utf16().collect();
    let (neg, digits) = match units.first()? {
        0x2D => (true, &units[1..]),
        0x2B => (false, &units[1..]),
        _ => (false, &units[..]),
    };
    if digits.is_empty() {
        return None;
    }
    // Accumulate negatively like Java so i64::MIN parses.
    let mut v: i64 = 0;
    for &u in digits {
        let d = java_digit(u)?;
        v = v.checked_mul(10)?.checked_sub(d)?;
    }
    if neg { Some(v) } else { v.checked_neg() }
}

/// Java `String.trim()` (strips chars <= U+0020 at both ends).
fn java_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c <= ' ')
}

/// vanilla: `WorldOptions.parseSeed`. `None` = empty (a random seed is chosen by the caller).
pub fn parse_seed(text: &str) -> Option<i64> {
    let t = java_trim(text);
    if t.is_empty() {
        return None;
    }
    Some(java_parse_long(t).unwrap_or_else(|| i64::from(java_string_hash(t))))
}

const MULTIPLIER: i64 = 0x5DEECE66D;
const INCREMENT: i64 = 11;
const MASK: i64 = (1 << 48) - 1;

/// vanilla: `LegacyRandomSource` (java.util.Random LCG), only what seeding needs.
#[derive(Clone, Debug)]
pub struct LegacyRandom {
    seed: i64,
}
impl LegacyRandom {
    pub fn new(seed: i64) -> Self {
        Self { seed: (seed ^ MULTIPLIER) & MASK }
    }
    pub fn next(&mut self, bits: u32) -> i32 {
        self.seed = self.seed.wrapping_mul(MULTIPLIER).wrapping_add(INCREMENT) & MASK;
        (self.seed >> (48 - bits)) as i32
    }
    pub fn next_long(&mut self) -> i64 {
        let hi = i64::from(self.next(32));
        let lo = i64::from(self.next(32));
        (hi << 32).wrapping_add(lo)
    }
}

static SEED_UNIQUIFIER: AtomicI64 = AtomicI64::new(8_682_522_807_148_012);

/// vanilla: `RandomSupport.generateUniqueSeed` (uniquifier * constant XOR nano time).
pub fn generate_unique_seed() -> i64 {
    let mut cur = SEED_UNIQUIFIER.load(Ordering::Relaxed);
    let next = loop {
        let next = cur.wrapping_mul(1_181_783_497_276_652_981);
        match SEED_UNIQUIFIER.compare_exchange(cur, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break next,
            Err(actual) => cur = actual,
        }
    };
    // System.nanoTime has an arbitrary origin; wall-clock nanos is an equivalent entropy source.
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as i64).unwrap_or(0);
    next ^ nanos
}

/// vanilla: `WorldOptions.randomSeed()` = `RandomSource.create().nextLong()`.
pub fn random_seed() -> i64 {
    LegacyRandom::new(generate_unique_seed()).next_long()
}

/// How the seed of a new world is chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SeedInput {
    Numeric(i64),
    /// Parsed like `level-seed`: numeric if `Long.parseLong` accepts it, else `String.hashCode`;
    /// empty/blank text selects a random seed.
    Text(String),
    Random,
}
impl SeedInput {
    pub fn resolve(&self) -> i64 {
        match self {
            SeedInput::Numeric(n) => *n,
            SeedInput::Text(t) => parse_seed(t).unwrap_or_else(random_seed),
            SeedInput::Random => random_seed(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_seed_matches_java_25() {
        // Expected values printed by Java 25: Long.parseLong(s.trim()) else s.trim().hashCode().
        assert_eq!(parse_seed("\u{661}\u{662}\u{663}"), Some(123)); // Arabic-Indic
        assert_eq!(parse_seed("\u{FF11}\u{FF12}\u{FF13}"), Some(123)); // full-width
        assert_eq!(parse_seed("+\u{664}\u{662}"), Some(42));
        assert_eq!(parse_seed("-\u{967}"), Some(-1)); // Devanagari
        assert_eq!(parse_seed("9223372036854775808"), Some(-1_773_151_197));
        assert_eq!(parse_seed("hello"), Some(99_162_322));
        assert_eq!(parse_seed(" 42 "), Some(42));
        assert_eq!(parse_seed("\u{a0}42"), Some(155_422)); // NBSP is not trimmed by Java
        assert_eq!(parse_seed("-9223372036854775808"), Some(i64::MIN));
        assert_eq!(parse_seed("\u{1D7CE}"), Some(i64::from(java_string_hash("\u{1D7CE}")))); // non-BMP digit
    }
    #[test]
    fn hash_matches_java() {
        assert_eq!(java_string_hash(""), 0);
        assert_eq!(java_string_hash("a"), 97);
        assert_eq!(java_string_hash("hello"), 99_162_322);
        // non-BMP char hashes over surrogate pairs
        assert_eq!(java_string_hash("😀"), 0xD83D * 31 + 0xDE00);
    }
    #[test]
    fn parse_seed_rules() {
        assert_eq!(parse_seed("  12345 "), Some(12345));
        assert_eq!(parse_seed("-42"), Some(-42));
        assert_eq!(parse_seed("+7"), Some(7));
        assert_eq!(parse_seed("9223372036854775807"), Some(i64::MAX));
        assert_eq!(parse_seed("-9223372036854775808"), Some(i64::MIN));
        // overflow -> hashCode of the trimmed string
        assert_eq!(parse_seed("9223372036854775808"), Some(i64::from(java_string_hash("9223372036854775808"))));
        assert_eq!(parse_seed("hello"), Some(99_162_322));
        assert_eq!(parse_seed("   "), None);
        assert_eq!(parse_seed(""), None);
        assert_eq!(parse_seed("-"), Some(i64::from(java_string_hash("-"))));
        assert_eq!(parse_seed("12 3"), Some(i64::from(java_string_hash("12 3"))));
    }
    #[test]
    fn legacy_random_matches_java_util_random() {
        // new java.util.Random(42).nextLong() == -5025562857975149833
        assert_eq!(LegacyRandom::new(42).next_long(), -5_025_562_857_975_149_833);
        assert_eq!(LegacyRandom::new(0).next_long(), -4_962_768_465_676_381_896);
    }
    #[test]
    fn random_seeds_differ() {
        assert_ne!(random_seed(), random_seed());
    }
}
