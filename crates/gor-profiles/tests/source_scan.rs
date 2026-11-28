//! The profile crate feeds the canonical hash, so it must not use unordered
//! collections, the wall clock or floating point. Comments are ignored.

use std::path::Path;

const FORBIDDEN: [&str; 6] = ["HashMap", "HashSet", "SystemTime", "Instant", "f32", "f64"];

/// Source with `//` and `/* */` comments removed; string literals are kept.
fn strip_comments(src: &str) -> String {
    let b: Vec<char> = src.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        match (b[i], b.get(i + 1).copied()) {
            ('/', Some('/')) => {
                while i < b.len() && b[i] != '\n' {
                    i += 1;
                }
            }
            ('/', Some('*')) => {
                i += 2;
                while i + 1 < b.len() && !(b[i] == '*' && b[i + 1] == '/') {
                    i += 1;
                }
                i += 2;
                out.push(' ');
            }
            ('"', _) => {
                out.push('"');
                i += 1;
                while i < b.len() && b[i] != '"' {
                    if b[i] == '\\' && i + 1 < b.len() {
                        out.push(b[i]);
                        i += 1;
                    }
                    out.push(b[i]);
                    i += 1;
                }
                out.push('"');
                i += 1;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

fn has_word(text: &str, word: &str) -> bool {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    let mut from = 0;
    while let Some(at) = text[from..].find(word) {
        let (start, end) = (from + at, from + at + word.len());
        if !text[..start].chars().next_back().is_some_and(is_ident) && !text[end..].chars().next().is_some_and(is_ident) {
            return true;
        }
        from = end;
    }
    false
}

#[test]
fn profile_source_has_no_hash_collections_wall_clock_or_floats() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut scanned = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        scanned += 1;
        let code = strip_comments(&std::fs::read_to_string(&path).unwrap());
        for word in FORBIDDEN {
            assert!(!has_word(&code, word), "{} uses {word}", path.display());
        }
    }
    assert!(scanned >= 5, "expected to scan the crate's modules, found {scanned}");
}

#[test]
fn the_scanner_flags_code_and_ignores_comments() {
    assert!(has_word(&strip_comments("let m: HashMap<u8, u8>;"), "HashMap"));
    assert!(has_word(&strip_comments("let x: f64 = 1.0;"), "f64"));
    assert!(!has_word(&strip_comments("// HashMap f64\nfn f() {}"), "f64"));
    assert!(!has_word(&strip_comments("/* Instant */ fn f() {}"), "Instant"));
    assert!(!has_word(&strip_comments("let buf64 = 1;"), "f64"));
}
