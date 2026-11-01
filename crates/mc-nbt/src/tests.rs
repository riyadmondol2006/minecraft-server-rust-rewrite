use crate::*;

fn sample() -> Tag {
    let mut c = Compound::new();
    c.insert("byte".into(), Tag::Byte(-3));
    c.insert("short".into(), Tag::Short(1234));
    c.insert("int".into(), Tag::Int(-99999));
    c.insert("long".into(), Tag::Long(1 << 40));
    c.insert("float".into(), Tag::Float(1.5));
    c.insert("double".into(), Tag::Double(-2.25));
    c.insert("str".into(), Tag::String("hé\0llo 😀".into()));
    c.insert("ba".into(), Tag::ByteArray(vec![1, -2, 3]));
    c.insert("ia".into(), Tag::IntArray(vec![1, 2, 3]));
    c.insert("la".into(), Tag::LongArray(vec![i64::MIN, 0, i64::MAX]));
    c.insert("list".into(), Tag::List(List::Int(vec![4, 5, 6])));
    c.insert("empty".into(), Tag::List(List::Empty));
    let mut inner = Compound::new();
    inner.insert("x".into(), Tag::Int(1));
    c.insert(
        "cl".into(),
        Tag::List(List::Compound(vec![inner.clone(), inner])),
    );
    Tag::Compound(c)
}

#[test]
fn binary_roundtrip() {
    let t = sample();
    let mut buf = Vec::new();
    write_named(&mut buf, "root", &t);
    let (name, t2, n) = read_named(&buf, ReadLimits::default()).unwrap();
    assert_eq!(name, "root");
    assert_eq!(n, buf.len());
    assert_eq!(t, t2);

    let mut buf = Vec::new();
    write_network(&mut buf, &t);
    let (t3, _) = read_network(&buf, ReadLimits::NETWORK).unwrap();
    assert_eq!(Some(t), t3);
}

#[test]
fn mutf8_special_chars() {
    let s = "a\0b😀";
    let enc = encode_mutf8(s);
    assert_eq!(
        &enc[..],
        &[b'a', 0xC0, 0x80, b'b', 0xED, 0xA0, 0xBD, 0xED, 0xB8, 0x80]
    );
    assert_eq!(decode_mutf8(&enc).unwrap(), s);
}

#[test]
fn depth_limit() {
    // 600 nested lists of lists.
    let mut buf = vec![9u8];
    for _ in 0..600 {
        buf.extend_from_slice(&[9, 0, 0, 0, 1]);
    }
    buf.extend_from_slice(&[0, 0, 0, 0, 0]);
    assert!(matches!(
        read_network(&buf, ReadLimits::NETWORK),
        Err(NbtError::TooDeep(_))
    ));
}

#[test]
fn quota_limit() {
    // Claimed 100M-element long array with no data must fail fast without allocating.
    let buf = [12u8, 0x05, 0xF5, 0xE1, 0x00];
    assert!(read_network(&buf, ReadLimits::NETWORK).is_err());
}

#[test]
fn snbt_roundtrip() {
    let t = sample();
    let s = to_snbt(&t);
    assert_eq!(parse_snbt(&s).unwrap(), t, "{s}");
    let p =
        parse_snbt("{a:1b, b: [1,2,3], c:'q\"x', d:[L;1L,2L], e:1.5f, f:true, g:stone}").unwrap();
    let c = p.as_compound().unwrap();
    assert_eq!(c["a"], Tag::Byte(1));
    assert_eq!(c["b"], Tag::List(List::Int(vec![1, 2, 3])));
    assert_eq!(c["c"], Tag::String("q\"x".into()));
    assert_eq!(c["d"], Tag::LongArray(vec![1, 2]));
    assert_eq!(c["e"], Tag::Float(1.5));
    assert_eq!(c["f"], Tag::Byte(1));
}
