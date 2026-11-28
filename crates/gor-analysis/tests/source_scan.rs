//! Nothing that could make an analysis depend on the machine may appear in this
//! crate's source: no unordered hash collections, no wall clock, no floats.
//! Comments are ignored; code and string literals are scanned.

use std::path::{Path, PathBuf};

const FORBIDDEN: [&str; 6] = ["HashMap", "HashSet", "SystemTime", "Instant", "f32", "f64"];

/// Source with `//` and (nested) `/* */` comments removed. String literals are
/// kept (and scanned), and comment markers inside them are not comments.
fn strip_comments(src: &str) -> String {
    let b: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < b.len() {
        match (b[i], b.get(i + 1).copied()) {
            ('/', Some('/')) => {
                while i < b.len() && b[i] != '\n' {
                    i += 1;
                }
            }
            ('/', Some('*')) => {
                let mut depth = 1;
                i += 2;
                while i < b.len() && depth > 0 {
                    match (b[i], b.get(i + 1).copied()) {
                        ('/', Some('*')) => {
                            depth += 1;
                            i += 2;
                        }
                        ('*', Some('/')) => {
                            depth -= 1;
                            i += 2;
                        }
                        _ => i += 1,
                    }
                }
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
                if i < b.len() {
                    out.push('"');
                    i += 1;
                }
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// Whole-word occurrences of `word` in `text`, as 1-based line numbers.
fn find_word(text: &str, word: &str) -> Vec<usize> {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    let mut hits = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let mut from = 0;
        while let Some(at) = line[from..].find(word) {
            let start = from + at;
            let end = start + word.len();
            let before_ok = !line[..start].chars().next_back().is_some_and(is_ident);
            let after_ok = !line[end..].chars().next().is_some_and(is_ident);
            if before_ok && after_ok {
                hits.push(n + 1);
            }
            from = end;
        }
    }
    hits
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn violations(src_dir: &Path) -> (usize, Vec<String>) {
    let mut files = Vec::new();
    rust_files(src_dir, &mut files);
    files.sort();
    let mut problems = Vec::new();
    for file in &files {
        let code = strip_comments(&std::fs::read_to_string(file).unwrap());
        for word in FORBIDDEN {
            for line in find_word(&code, word) {
                problems.push(format!("{}:{line}: {word}", file.display()));
            }
        }
    }
    (files.len(), problems)
}

#[test]
fn gor_analysis_source_has_no_hash_collections_wall_clock_or_floats() {
    let (count, problems) = violations(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
    assert!(
        count >= 5,
        "expected to scan the crate's modules, found {count} files"
    );
    assert!(
        problems.is_empty(),
        "nondeterministic constructs found:\n{}",
        problems.join("\n")
    );
}

#[test]
fn the_scanner_flags_code_and_ignores_comments() {
    let flagged = |src: &str| {
        FORBIDDEN
            .iter()
            .any(|w| !find_word(&strip_comments(src), w).is_empty())
    };
    assert!(flagged("let m: HashMap<u8, u8> = HashMap::new();"));
    assert!(flagged("use std::collections::HashSet;"));
    assert!(flagged("let t = std::time::Instant::now();"));
    assert!(flagged("let t = std::time::SystemTime::now();"));
    assert!(flagged("let x: f64 = 1.0;"));
    assert!(flagged("fn f(x: f32) {}"));
    assert!(flagged("let s = \"f64\";"), "string literals are scanned");
    assert!(!flagged("// HashMap f64 Instant"));
    assert!(!flagged("/// uses a HashSet? no: f32 f64\nfn f() {}"));
    assert!(!flagged(
        "/* SystemTime /* nested f64 */ still comment */ fn f() {}"
    ));
    assert!(
        !flagged("let buf64 = 1; let my_f32x = 2; let InstantX = 3;"),
        "whole words only"
    );
    assert!(
        !flagged("let s = \"//\"; let n = 1;"),
        "a comment marker inside a string is not a comment"
    );
    assert!(flagged("let s = \"//\"; let x: f64 = 1.0;"));
}
