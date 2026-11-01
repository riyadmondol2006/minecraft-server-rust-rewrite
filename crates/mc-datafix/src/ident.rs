//! `Identifier.tryParse` / `NamespacedSchema.ensureNamespaced`.

fn valid_path_char(c: char) -> bool {
    c == '_' || c == '-' || c.is_ascii_lowercase() || c.is_ascii_digit() || c == '/' || c == '.'
}
fn valid_namespace_char(c: char) -> bool {
    c == '_' || c == '-' || c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.'
}
pub fn is_valid_path(p: &str) -> bool {
    p.chars().all(valid_path_char)
}
pub fn is_valid_namespace(n: &str) -> bool {
    n != ".." && n.chars().all(valid_namespace_char)
}

/// vanilla: Identifier.tryParse -> (namespace, path)
pub fn try_parse(s: &str) -> Option<(&str, &str)> {
    match s.find(':') {
        Some(i) => {
            let path = &s[i + 1..];
            if !is_valid_path(path) {
                return None;
            }
            if i != 0 {
                let ns = &s[..i];
                if is_valid_namespace(ns) { Some((ns, path)) } else { None }
            } else {
                Some(("minecraft", path))
            }
        }
        None => {
            if is_valid_path(s) {
                Some(("minecraft", s))
            } else {
                None
            }
        }
    }
}

/// vanilla: NamespacedSchema.ensureNamespaced
pub fn ensure_namespaced(s: &str) -> String {
    match try_parse(s) {
        Some((ns, path)) => format!("{ns}:{path}"),
        None => s.to_owned(),
    }
}

/// `ensureNamespaced` in place; returns whether the string changed.
pub fn namespace_in_place(s: &mut String) {
    if let Some((ns, path)) = try_parse(s)
        && s.len() != ns.len() + 1 + path.len()
    {
        *s = format!("{ns}:{path}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn namespacing() {
        assert_eq!(ensure_namespaced("stone"), "minecraft:stone");
        assert_eq!(ensure_namespaced("minecraft:stone"), "minecraft:stone");
        assert_eq!(ensure_namespaced(":stone"), "minecraft:stone");
        assert_eq!(ensure_namespaced("Stone"), "Stone");
        assert_eq!(ensure_namespaced("a:b:c"), "a:b:c");
        assert_eq!(ensure_namespaced(""), "minecraft:");
        assert_eq!(ensure_namespaced("..:x"), "..:x");
        let mut s = String::from("dirt");
        namespace_in_place(&mut s);
        assert_eq!(s, "minecraft:dirt");
    }
}
