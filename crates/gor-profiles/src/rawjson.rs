//! The source text of each top-level property value of a JSON object.
//!
//! `serde_json` (built without `arbitrary_precision`) turns `8.5`, `8.50000`
//! and `85e-1` into the same binary number, so the original spelling is gone
//! by the time a `Value` exists. Profile numbers must be converted exactly
//! from what the author wrote, and exponents must be refused, so this scanner
//! recovers the literal text. It runs only on text `serde_json` has already
//! accepted, so it needs no error reporting of its own.

use std::collections::BTreeMap;

/// Map each top-level key to the raw text of its value. `None` if `text` is
/// not an object (or not well-formed). Duplicate keys: the last one wins, as
/// in `serde_json::Value`.
pub(crate) fn top_level_values(text: &str) -> Option<BTreeMap<String, String>> {
    let b = text.as_bytes();
    let mut i = skip_ws(b, 0);
    if b.get(i) != Some(&b'{') {
        return None;
    }
    i = skip_ws(b, i + 1);
    let mut out = BTreeMap::new();
    if b.get(i) == Some(&b'}') {
        return Some(out);
    }
    loop {
        i = skip_ws(b, i);
        if b.get(i) != Some(&b'"') {
            return None;
        }
        let key_end = string_end(b, i)?;
        let key: String = serde_json::from_str(text.get(i..key_end)?).ok()?;
        i = skip_ws(b, key_end);
        if b.get(i) != Some(&b':') {
            return None;
        }
        let start = skip_ws(b, i + 1);
        let end = value_end(b, start)?;
        out.insert(key, text.get(start..end)?.to_string());
        i = skip_ws(b, end);
        match b.get(i) {
            Some(b',') => i += 1,
            Some(b'}') => return Some(out),
            _ => return None,
        }
    }
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while matches!(b.get(i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
        i += 1;
    }
    i
}

/// `b[start]` is an opening quote; returns the index just past the closing one.
fn string_end(b: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    loop {
        match b.get(i)? {
            b'\\' => i += 2,
            b'"' => return Some(i + 1),
            _ => i += 1,
        }
    }
}

/// Index just past the value starting at `start`.
fn value_end(b: &[u8], start: usize) -> Option<usize> {
    match b.get(start)? {
        b'"' => string_end(b, start),
        b'{' | b'[' => {
            let mut depth = 0usize;
            let mut i = start;
            loop {
                match b.get(i)? {
                    b'"' => i = string_end(b, i)?,
                    b'{' | b'[' => {
                        depth += 1;
                        i += 1;
                    }
                    b'}' | b']' => {
                        depth -= 1;
                        i += 1;
                        if depth == 0 {
                            return Some(i);
                        }
                    }
                    _ => i += 1,
                }
            }
        }
        _ => {
            let mut i = start;
            while let Some(c) = b.get(i) {
                if matches!(c, b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r') {
                    break;
                }
                i += 1;
            }
            (i > start).then_some(i)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_number_spelling_and_skips_nested_values() {
        let text = r#" { "a" : 8.50 , "b":{"x":[1,{"y":"}"}],"z":"\"]"}, "c":1e3,"dA":-0.125, "e": "s,}" ,"f":[] } "#;
        let m = top_level_values(text).unwrap();
        assert_eq!(m["a"], "8.50");
        assert_eq!(m["b"], r#"{"x":[1,{"y":"}"}],"z":"\"]"}"#);
        assert_eq!(m["c"], "1e3");
        assert_eq!(m["dA"], "-0.125");
        assert_eq!(m["e"], r#""s,}""#);
        assert_eq!(m["f"], "[]");
        assert_eq!(m.len(), 6);
    }

    #[test]
    fn empty_object_duplicates_and_non_objects() {
        assert_eq!(top_level_values("{}").unwrap().len(), 0);
        assert_eq!(top_level_values(r#"{"a":1,"a":2}"#).unwrap()["a"], "2");
        assert!(top_level_values("[1]").is_none());
        assert!(top_level_values("5").is_none());
    }
}
