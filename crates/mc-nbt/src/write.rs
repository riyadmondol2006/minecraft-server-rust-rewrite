use crate::encode_mutf8;
use crate::tag::{Compound, List, Tag, TagType};

fn write_string(out: &mut Vec<u8>, s: &str) {
    let b = encode_mutf8(s);
    // Vanilla throws on strings over 65535 bytes; we truncate at a char boundary-agnostic byte
    // limit only as a last resort to avoid producing corrupt data.
    let len = b.len().min(u16::MAX as usize);
    out.extend_from_slice(&(len as u16).to_be_bytes());
    out.extend_from_slice(&b[..len]);
}

pub fn write_tag_payload(out: &mut Vec<u8>, tag: &Tag) {
    match tag {
        Tag::Byte(v) => out.push(*v as u8),
        Tag::Short(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Int(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Long(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Float(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Double(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::ByteArray(v) => {
            out.extend_from_slice(&(v.len() as i32).to_be_bytes());
            out.extend(v.iter().map(|&b| b as u8));
        }
        Tag::String(s) => write_string(out, s),
        Tag::List(l) => write_list(out, l),
        Tag::Compound(c) => write_compound(out, c),
        Tag::IntArray(v) => {
            out.extend_from_slice(&(v.len() as i32).to_be_bytes());
            out.reserve(v.len() * 4);
            for x in v {
                out.extend_from_slice(&x.to_be_bytes());
            }
        }
        Tag::LongArray(v) => {
            out.extend_from_slice(&(v.len() as i32).to_be_bytes());
            out.reserve(v.len() * 8);
            for x in v {
                out.extend_from_slice(&x.to_be_bytes());
            }
        }
    }
}

fn write_compound(out: &mut Vec<u8>, c: &Compound) {
    for (k, v) in c {
        out.push(v.tag_type() as u8);
        write_string(out, k);
        write_tag_payload(out, v);
    }
    out.push(TagType::End as u8);
}

fn write_list(out: &mut Vec<u8>, l: &List) {
    out.push(l.element_type() as u8);
    out.extend_from_slice(&(l.len() as i32).to_be_bytes());
    macro_rules! each {
        ($v:expr, $f:expr) => {
            for x in $v {
                $f(out, x)
            }
        };
    }
    match l {
        List::Empty => {}
        List::Byte(v) => out.extend(v.iter().map(|&b| b as u8)),
        List::Short(v) => each!(v, |o: &mut Vec<u8>, x: &i16| o
            .extend_from_slice(&x.to_be_bytes())),
        List::Int(v) => each!(v, |o: &mut Vec<u8>, x: &i32| o
            .extend_from_slice(&x.to_be_bytes())),
        List::Long(v) => each!(v, |o: &mut Vec<u8>, x: &i64| o
            .extend_from_slice(&x.to_be_bytes())),
        List::Float(v) => each!(v, |o: &mut Vec<u8>, x: &f32| o
            .extend_from_slice(&x.to_be_bytes())),
        List::Double(v) => each!(v, |o: &mut Vec<u8>, x: &f64| o
            .extend_from_slice(&x.to_be_bytes())),
        List::ByteArray(v) => {
            for a in v {
                out.extend_from_slice(&(a.len() as i32).to_be_bytes());
                out.extend(a.iter().map(|&b| b as u8));
            }
        }
        List::String(v) => each!(v, |o: &mut Vec<u8>, x: &String| write_string(o, x)),
        List::List(v) => each!(v, write_list),
        List::Compound(v) => each!(v, write_compound),
        List::IntArray(v) => {
            for a in v {
                write_tag_payload(out, &Tag::IntArray(a.clone()));
            }
        }
        List::LongArray(v) => {
            for a in v {
                out.extend_from_slice(&(a.len() as i32).to_be_bytes());
                for x in a {
                    out.extend_from_slice(&x.to_be_bytes());
                }
            }
        }
    }
}

/// Write a named root tag (file format).
pub fn write_named(out: &mut Vec<u8>, name: &str, tag: &Tag) {
    out.push(tag.tag_type() as u8);
    write_string(out, name);
    write_tag_payload(out, tag);
}

/// Write a nameless root tag (network format since 1.20.2).
pub fn write_network(out: &mut Vec<u8>, tag: &Tag) {
    out.push(tag.tag_type() as u8);
    write_tag_payload(out, tag);
}
