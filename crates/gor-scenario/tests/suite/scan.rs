//! Determinism guard: the crate's source must not use unordered collections,
//! clocks or floating point (comments may talk about them).

use std::fs;
use std::path::{Path, PathBuf};

const FORBIDDEN: [&str; 6] = ["HashMap", "HashSet", "SystemTime", "Instant", "f32", "f64"];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The text with `//` line comments (doc comments included) and `/* */` block
/// comments blanked out, keeping line numbers.
fn without_comments(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut in_string = false;
    while i < bytes.len() {
        let c = bytes[i];
        if in_string {
            out.push(c as char);
            if c == b'\\' && i + 1 < bytes.len() {
                out.push(bytes[i + 1] as char);
                i += 2;
                continue;
            }
            if c == b'"' {
                in_string = false;
            }
            i += 1;
        } else if c == b'"' {
            in_string = true;
            out.push('"');
            i += 1;
        } else if c == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if c == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i += 2;
        } else {
            out.push(c as char);
            i += 1;
        }
    }
    out
}

fn is_word_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// `(line, word)` for every whole-word occurrence of a forbidden name.
fn violations(code: &str) -> Vec<(usize, &'static str)> {
    let mut found = Vec::new();
    for (n, line) in code.lines().enumerate() {
        let b = line.as_bytes();
        for word in FORBIDDEN {
            let mut from = 0;
            while let Some(at) = line[from..].find(word) {
                let start = from + at;
                let end = start + word.len();
                // A number literal's suffix (`1.5f64`) counts as the type.
                let is_float_type = word == "f32" || word == "f64";
                let before_ok = start == 0
                    || !is_word_char(b[start - 1])
                    || (is_float_type && b[start - 1].is_ascii_digit());
                let after_ok = end >= b.len() || !is_word_char(b[end]);
                if before_ok && after_ok {
                    found.push((n + 1, word));
                }
                from = end;
            }
        }
    }
    found
}

#[test]
fn the_scanner_itself_works() {
    assert!(violations("let m: HashMap<u8, u8>;").contains(&(1, "HashMap")));
    assert!(violations("let x: f64 = 1.5;").contains(&(1, "f64")));
    assert!(violations("let x = 1.5f32;").contains(&(1, "f32")));
    assert!(violations("let t = std::time::Instant::now();").contains(&(1, "Instant")));
    assert!(violations("let t = std::time::SystemTime::now();").contains(&(1, "SystemTime")));
    assert!(violations("use std::collections::HashSet;").contains(&(1, "HashSet")));
    // Whole words only, and comments are ignored.
    assert!(violations("let instantiate = Instantaneous;").is_empty());
    assert!(violations("fn byte32() {} let i64_value = 0; let v: i64 = 1;").is_empty());
    assert!(
        violations(&without_comments(
            "// HashMap is banned\nlet a = 1; /* f64 */ let b = 2;\n/// SystemTime"
        ))
        .is_empty()
    );
    assert_eq!(
        violations(&without_comments("// ok\nlet a: f64 = 1;")),
        [(2, "f64")]
    );
}

#[test]
fn the_source_has_no_unordered_collections_clocks_or_floats() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    assert!(files.len() >= 8, "found only {files:?}");
    let mut problems = Vec::new();
    for file in files {
        let code = without_comments(&fs::read_to_string(&file).unwrap());
        for (line, word) in violations(&code) {
            problems.push(format!("{}:{line}: {word}", file.display()));
        }
    }
    assert!(
        problems.is_empty(),
        "forbidden in canonical code:\n{}",
        problems.join("\n")
    );
}
