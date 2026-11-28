//! Canonical JSON and SHA-256.
//!
//! Two runs are "the same" when their canonical bytes are the same. To make
//! that hold across Windows, the Linux container, the UI and the CLI, the
//! canonical form is deliberately strict:
//!
//! * object keys are sorted bytewise **by this writer** (it does not rely on
//!   `serde_json`'s map ordering, which a `preserve_order` feature elsewhere
//!   in the build could silently change);
//! * no insignificant whitespace;
//! * **floating-point numbers are rejected** — canonical values are integers,
//!   strings, booleans, null, arrays and objects only;
//! * strings are UTF-8 with JSON escaping as produced by `serde_json`.

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Why a value has no canonical form.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CanonError {
    /// `serde` could not turn the value into JSON at all.
    #[error("value cannot be serialised: {0}")]
    Serialize(String),
    /// A float was found. `path` is a JSON-pointer-like location.
    #[error("canonical JSON forbids floating-point numbers: found {value} at {path}")]
    Float { value: String, path: String },
}

/// Serialise `value` to canonical JSON bytes.
pub fn to_canonical_bytes<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>, CanonError> {
    let v = serde_json::to_value(value).map_err(|e| CanonError::Serialize(e.to_string()))?;
    value_to_canonical_bytes(&v)
}

/// Canonical bytes of an already-parsed JSON value.
pub fn value_to_canonical_bytes(v: &Value) -> Result<Vec<u8>, CanonError> {
    let mut out = Vec::with_capacity(256);
    let mut path = String::from("$");
    write_value(v, &mut out, &mut path)?;
    Ok(out)
}

/// Canonical JSON as a `String` (always valid UTF-8).
pub fn to_canonical_string<T: Serialize + ?Sized>(value: &T) -> Result<String, CanonError> {
    let bytes = to_canonical_bytes(value)?;
    Ok(String::from_utf8(bytes).expect("canonical JSON is UTF-8"))
}

fn write_value(v: &Value, out: &mut Vec<u8>, path: &mut String) -> Result<(), CanonError> {
    match v {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(true) => out.extend_from_slice(b"true"),
        Value::Bool(false) => out.extend_from_slice(b"false"),
        Value::Number(n) => {
            if !(n.is_i64() || n.is_u64()) {
                return Err(CanonError::Float { value: n.to_string(), path: path.clone() });
            }
            out.extend_from_slice(n.to_string().as_bytes());
        }
        Value::String(s) => write_string(s, out),
        Value::Array(items) => {
            out.push(b'[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                let mark = path.len();
                path.push_str(&format!("[{i}]"));
                write_value(item, out, path)?;
                path.truncate(mark);
            }
            out.push(b']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_unstable_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
            out.push(b'{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_string(key, out);
                out.push(b':');
                let mark = path.len();
                path.push('.');
                path.push_str(key);
                write_value(&map[key], out, path)?;
                path.truncate(mark);
            }
            out.push(b'}');
        }
    }
    Ok(())
}

fn write_string(s: &str, out: &mut Vec<u8>) {
    // serde_json's string escaping is deterministic and platform-independent.
    let quoted = serde_json::to_string(s).expect("a str always serialises");
    out.extend_from_slice(quoted.as_bytes());
}

/// Lowercase hexadecimal SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex_lower(&Sha256::digest(bytes))
}

/// SHA-256 of the canonical JSON of `value`.
pub fn digest_of<T: Serialize + ?Sized>(value: &T) -> Result<String, CanonError> {
    Ok(sha256_hex(&to_canonical_bytes(value)?))
}

/// Lowercase hex encoding.
pub fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

/// Incremental SHA-256 over newline-terminated canonical lines.
///
/// Used for event digests: feed each record's canonical bytes with
/// [`LineDigest::push_line`]; the result is independent of how the records
/// were batched.
#[derive(Clone, Default)]
pub struct LineDigest {
    hasher: Sha256,
    lines: u64,
}

impl LineDigest {
    pub fn new() -> Self {
        Self::default()
    }

    /// Hash `line` followed by a single `\n`.
    pub fn push_line(&mut self, line: &[u8]) {
        self.hasher.update(line);
        self.hasher.update(b"\n");
        self.lines += 1;
    }

    /// Number of lines hashed so far.
    pub fn lines(&self) -> u64 {
        self.lines
    }

    /// Finish and return lowercase hex.
    pub fn finish(self) -> String {
        hex_lower(&self.hasher.finalize())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keys_are_sorted_regardless_of_insertion_order() {
        let a = to_canonical_string(&json!({"b": 1, "a": 2, "c": {"z": 1, "y": 2}})).unwrap();
        assert_eq!(a, r#"{"a":2,"b":1,"c":{"y":2,"z":1}}"#);
    }

    #[test]
    fn golden_bytes_are_stable() {
        // If this test ever changes, every stored hash in the project changes.
        let v = json!({"tick": 25, "kind": "observation.delivered", "entity": "drone-1",
                       "neg": -7, "list": [3, 2, 1], "flag": true, "none": null,
                       "text": "Valley Yard \u{2014} \"north\"\n"});
        let s = to_canonical_string(&v).unwrap();
        assert_eq!(
            s,
            "{\"entity\":\"drone-1\",\"flag\":true,\"kind\":\"observation.delivered\",\"list\":[3,2,1],\"neg\":-7,\"none\":null,\"text\":\"Valley Yard \u{2014} \\\"north\\\"\\n\",\"tick\":25}"
        );
        // Pinned: computed independently by this crate and by `sha256sum`.
        assert_eq!(sha256_hex(s.as_bytes()), "1edf23287dbed817c61bdeb6deff13a04af821f13f686390096392b4f1f360eb");
    }

    #[test]
    fn floats_are_rejected_with_their_location() {
        let err = to_canonical_bytes(&json!({"a": {"b": [1, 2.5]}})).unwrap_err();
        assert_eq!(err, CanonError::Float { value: "2.5".into(), path: "$.a.b[1]".into() });
    }

    #[test]
    fn large_unsigned_and_negative_integers_survive() {
        let s = to_canonical_string(&json!({"u": u64::MAX, "i": i64::MIN})).unwrap();
        assert_eq!(s, format!("{{\"i\":{},\"u\":{}}}", i64::MIN, u64::MAX));
    }

    #[test]
    fn sha256_known_answers() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn line_digest_equals_hash_of_joined_lines() {
        let mut d = LineDigest::new();
        d.push_line(b"one");
        d.push_line(b"two");
        assert_eq!(d.lines(), 2);
        assert_eq!(d.finish(), sha256_hex(b"one\ntwo\n"));
    }
}
