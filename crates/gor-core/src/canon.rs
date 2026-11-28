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
///
/// A float is rejected whatever its value. `serde_json::to_value` turns NaN
/// and the infinities into `null`, so a pre-pass over the value itself
/// (`FloatScan`) reports those as [`CanonError::Float`] before conversion.
pub fn to_canonical_bytes<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>, CanonError> {
    let mut path = String::from("$");
    value.serialize(FloatScan { path: &mut path }).map_err(|e| match e {
        ScanError::Float { value, path } => CanonError::Float { value, path },
        ScanError::Other(m) => CanonError::Serialize(m),
    })?;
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

/// Failure of the float pre-scan.
#[derive(Debug)]
enum ScanError {
    Float { value: String, path: String },
    Other(String),
}

impl std::fmt::Display for ScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScanError::Float { value, path } => write!(f, "float {value} at {path}"),
            ScanError::Other(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for ScanError {}

impl serde::ser::Error for ScanError {
    fn custom<T: std::fmt::Display>(msg: T) -> Self {
        ScanError::Other(msg.to_string())
    }
}

/// A `serde` serializer that writes nothing and fails on a **non-finite**
/// float (finite floats are left for the later pass, which rejects them with
/// their own text). `path` is the JSON-pointer-like location reached so far.
struct FloatScan<'a> {
    path: &'a mut String,
}

/// Walks the children of a sequence, tuple, map or struct.
struct ScanCompound<'a> {
    path: &'a mut String,
    index: usize,
    key: Option<String>,
}

impl<'a> ScanCompound<'a> {
    fn new(path: &'a mut String) -> Self {
        ScanCompound { path, index: 0, key: None }
    }
    fn child<T: Serialize + ?Sized>(&mut self, segment: &str, value: &T) -> Result<(), ScanError> {
        let mark = self.path.len();
        self.path.push_str(segment);
        let r = value.serialize(FloatScan { path: &mut *self.path });
        self.path.truncate(mark);
        r
    }
    fn element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), ScanError> {
        let segment = format!("[{}]", self.index);
        self.index += 1;
        self.child(&segment, value)
    }
    fn field<T: Serialize + ?Sized>(&mut self, name: &str, value: &T) -> Result<(), ScanError> {
        self.child(&format!(".{name}"), value)
    }
}

fn scan_float(v: f64, path: &str) -> Result<(), ScanError> {
    if v.is_finite() { Ok(()) } else { Err(ScanError::Float { value: v.to_string(), path: path.to_string() }) }
}

macro_rules! scan_leaf {
    ($($method:ident($ty:ty)),* $(,)?) => {
        $(fn $method(self, _v: $ty) -> Result<(), ScanError> { Ok(()) })*
    };
}

impl<'a> serde::Serializer for FloatScan<'a> {
    type Ok = ();
    type Error = ScanError;
    type SerializeSeq = ScanCompound<'a>;
    type SerializeTuple = ScanCompound<'a>;
    type SerializeTupleStruct = ScanCompound<'a>;
    type SerializeTupleVariant = ScanCompound<'a>;
    type SerializeMap = ScanCompound<'a>;
    type SerializeStruct = ScanCompound<'a>;
    type SerializeStructVariant = ScanCompound<'a>;

    scan_leaf!(
        serialize_bool(bool),
        serialize_i8(i8),
        serialize_i16(i16),
        serialize_i32(i32),
        serialize_i64(i64),
        serialize_i128(i128),
        serialize_u8(u8),
        serialize_u16(u16),
        serialize_u32(u32),
        serialize_u64(u64),
        serialize_u128(u128),
        serialize_char(char),
        serialize_str(&str),
        serialize_bytes(&[u8]),
    );

    fn serialize_f32(self, v: f32) -> Result<(), ScanError> {
        scan_float(f64::from(v), self.path)
    }
    fn serialize_f64(self, v: f64) -> Result<(), ScanError> {
        scan_float(v, self.path)
    }
    fn serialize_none(self) -> Result<(), ScanError> {
        Ok(())
    }
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<(), ScanError> {
        value.serialize(self)
    }
    fn serialize_unit(self) -> Result<(), ScanError> {
        Ok(())
    }
    fn serialize_unit_struct(self, _name: &'static str) -> Result<(), ScanError> {
        Ok(())
    }
    fn serialize_unit_variant(self, _name: &'static str, _index: u32, _variant: &'static str) -> Result<(), ScanError> {
        Ok(())
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(self, _name: &'static str, value: &T) -> Result<(), ScanError> {
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<(), ScanError> {
        ScanCompound::new(self.path).field(variant, value)
    }
    fn serialize_seq(self, _len: Option<usize>) -> Result<ScanCompound<'a>, ScanError> {
        Ok(ScanCompound::new(self.path))
    }
    fn serialize_tuple(self, _len: usize) -> Result<ScanCompound<'a>, ScanError> {
        Ok(ScanCompound::new(self.path))
    }
    fn serialize_tuple_struct(self, _name: &'static str, _len: usize) -> Result<ScanCompound<'a>, ScanError> {
        Ok(ScanCompound::new(self.path))
    }
    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<ScanCompound<'a>, ScanError> {
        Ok(ScanCompound::new(self.path))
    }
    fn serialize_map(self, _len: Option<usize>) -> Result<ScanCompound<'a>, ScanError> {
        Ok(ScanCompound::new(self.path))
    }
    fn serialize_struct(self, _name: &'static str, _len: usize) -> Result<ScanCompound<'a>, ScanError> {
        Ok(ScanCompound::new(self.path))
    }
    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<ScanCompound<'a>, ScanError> {
        Ok(ScanCompound::new(self.path))
    }
    fn is_human_readable(&self) -> bool {
        true
    }
}

impl serde::ser::SerializeSeq for ScanCompound<'_> {
    type Ok = ();
    type Error = ScanError;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), ScanError> {
        self.element(value)
    }
    fn end(self) -> Result<(), ScanError> {
        Ok(())
    }
}

impl serde::ser::SerializeTuple for ScanCompound<'_> {
    type Ok = ();
    type Error = ScanError;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), ScanError> {
        self.element(value)
    }
    fn end(self) -> Result<(), ScanError> {
        Ok(())
    }
}

impl serde::ser::SerializeTupleStruct for ScanCompound<'_> {
    type Ok = ();
    type Error = ScanError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), ScanError> {
        self.element(value)
    }
    fn end(self) -> Result<(), ScanError> {
        Ok(())
    }
}

impl serde::ser::SerializeTupleVariant for ScanCompound<'_> {
    type Ok = ();
    type Error = ScanError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), ScanError> {
        self.element(value)
    }
    fn end(self) -> Result<(), ScanError> {
        Ok(())
    }
}

impl serde::ser::SerializeMap for ScanCompound<'_> {
    type Ok = ();
    type Error = ScanError;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), ScanError> {
        self.key = Some(match serde_json::to_value(key) {
            Ok(Value::String(s)) => s,
            Ok(other) => other.to_string(),
            Err(_) => "?".to_string(),
        });
        Ok(())
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), ScanError> {
        let key = self.key.take().unwrap_or_default();
        self.field(&key, value)
    }
    fn end(self) -> Result<(), ScanError> {
        Ok(())
    }
}

impl serde::ser::SerializeStruct for ScanCompound<'_> {
    type Ok = ();
    type Error = ScanError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, key: &'static str, value: &T) -> Result<(), ScanError> {
        self.field(key, value)
    }
    fn end(self) -> Result<(), ScanError> {
        Ok(())
    }
}

impl serde::ser::SerializeStructVariant for ScanCompound<'_> {
    type Ok = ();
    type Error = ScanError;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, key: &'static str, value: &T) -> Result<(), ScanError> {
        self.field(key, value)
    }
    fn end(self) -> Result<(), ScanError> {
        Ok(())
    }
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

    #[derive(serde::Serialize)]
    struct HasFloat {
        x: f64,
    }

    #[test]
    fn non_finite_floats_are_rejected_not_turned_into_null() {
        for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let err = to_canonical_string(&HasFloat { x: v }).unwrap_err();
            assert!(matches!(&err, CanonError::Float { path, .. } if path == "$.x"), "{v}: {err:?}");
        }
        let err = to_canonical_bytes(&vec![(1u8, f32::NAN)]).unwrap_err();
        assert!(matches!(&err, CanonError::Float { path, .. } if path == "$[0][1]"), "{err:?}");
        let mut m = std::collections::BTreeMap::new();
        m.insert("k".to_string(), vec![0.5f64, f64::INFINITY]);
        let err = to_canonical_bytes(&m).unwrap_err();
        assert!(matches!(&err, CanonError::Float { path, .. } if path == "$.k[1]"), "{err:?}");
    }

    #[test]
    fn finite_floats_stay_rejected_and_other_values_are_untouched() {
        for v in [0.0, -0.0, 1.5, 1.0] {
            assert!(matches!(to_canonical_bytes(&HasFloat { x: v }), Err(CanonError::Float { .. })), "{v}");
        }
        #[derive(serde::Serialize)]
        enum E {
            Unit,
            New(i64),
            Tuple(u8, String),
            Struct { a: Option<i64>, b: [u8; 2] },
        }
        let items = vec![E::Unit, E::New(-3), E::Tuple(7, "x".into()), E::Struct { a: None, b: [1, 2] }];
        assert_eq!(
            to_canonical_string(&items).unwrap(),
            to_canonical_string(&serde_json::to_value(&items).unwrap()).unwrap()
        );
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
