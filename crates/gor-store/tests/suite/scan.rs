//! Source scan: no unordered collections and no clocks in `src/`.

use std::path::Path;

fn code_without_comments(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut in_block = false;
    for (n, line) in text.lines().enumerate() {
        let mut rest = line;
        let mut code = String::new();
        loop {
            if in_block {
                match rest.find("*/") {
                    Some(end) => {
                        rest = &rest[end + 2..];
                        in_block = false;
                    }
                    None => break,
                }
            } else {
                let line_comment = rest.find("//");
                let block = rest.find("/*");
                match (line_comment, block) {
                    (Some(l), Some(b)) if b < l => {
                        code.push_str(&rest[..b]);
                        rest = &rest[b + 2..];
                        in_block = true;
                    }
                    (Some(l), _) => {
                        code.push_str(&rest[..l]);
                        break;
                    }
                    (None, Some(b)) => {
                        code.push_str(&rest[..b]);
                        rest = &rest[b + 2..];
                        in_block = true;
                    }
                    (None, None) => {
                        code.push_str(rest);
                        break;
                    }
                }
            }
        }
        out.push((n + 1, code));
    }
    out
}

#[test]
fn src_has_no_hash_collections_and_no_clock_outside_comments() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let forbidden = [
        "HashMap",
        "HashSet",
        "SystemTime",
        "Instant",
        "chrono",
        "UNIX_EPOCH",
    ];
    let mut checked = 0;
    let mut hits = Vec::new();
    for entry in std::fs::read_dir(&src).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        checked += 1;
        let text = std::fs::read_to_string(&path).unwrap();
        for (line, code) in code_without_comments(&text) {
            for word in forbidden {
                if code.contains(word) {
                    hits.push(format!(
                        "{}:{line}: {word}",
                        path.file_name().unwrap().to_string_lossy()
                    ));
                }
            }
        }
    }
    assert!(checked >= 8, "scanned {checked} files");
    assert!(hits.is_empty(), "forbidden in src: {hits:#?}");
}

#[test]
fn the_scanner_itself_sees_code_and_ignores_comments() {
    let sample = "let a = 1; // HashMap in a comment\n/* HashSet\n still comment */ let b = SystemTime::now();\nlet c = 2;";
    let lines = code_without_comments(sample);
    let all: String = lines
        .iter()
        .map(|(_, c)| c.as_str())
        .collect::<Vec<_>>()
        .join("|");
    assert!(!all.contains("HashMap") && !all.contains("HashSet"));
    assert!(all.contains("SystemTime"));
}
