//! The ZIP container: deterministic writing, defensive reading.
//!
//! Writing: entries sorted by path, deflate, timestamp 1980-01-01 00:00:00,
//! fixed permissions, no extra fields, no comment, so equal inputs give
//! byte-identical archives.
//!
//! Reading never trusts the archive: names are validated, the entry count and
//! the declared sizes are checked **before** anything is inflated, and each
//! entry is read through a limit equal to its declared size.

use crate::error::BundleError;
use crate::format::{MAX_ENTRIES, MAX_ENTRY_BYTES, MAX_TOTAL_BYTES};
use gor_core::pack::{find_case_collision, is_safe_relative_path};
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter};

/// Where a problem with the archive as a whole is reported.
pub const WHOLE_FILE: &str = "(the bundle file)";

/// Write `files` as a deterministic ZIP.
pub fn write_zip(files: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>, BundleError> {
    let mut total = 0u64;
    for (path, bytes) in files {
        let len = bytes.len() as u64;
        if len > MAX_ENTRY_BYTES {
            return Err(BundleError::TooLarge { what: format!("'{path}'"), limit: MAX_ENTRY_BYTES, found: len });
        }
        total += len;
    }
    if total > MAX_TOTAL_BYTES {
        return Err(BundleError::TooLarge { what: "the bundle's contents".into(), limit: MAX_TOTAL_BYTES, found: total });
    }
    if files.len() as u64 > MAX_ENTRIES {
        return Err(BundleError::TooLarge {
            what: "the number of bundle entries".into(),
            limit: MAX_ENTRIES,
            found: files.len() as u64,
        });
    }
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(6))
        .last_modified_time(DateTime::default())
        .unix_permissions(0o644)
        .large_file(false);
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let zip_err = |e: zip::result::ZipError| BundleError::malformed(WHOLE_FILE, format!("cannot be written: {e}"));
    for (path, bytes) in files {
        writer.start_file(path.as_str(), options).map_err(zip_err)?;
        writer.write_all(bytes).map_err(|e| BundleError::io(path.clone(), e))?;
    }
    let cursor = writer.finish().map_err(zip_err)?;
    Ok(cursor.into_inner())
}

/// Read every entry of an archive, applying the safety rules. All-or-nothing:
/// the first problem found is returned and nothing else is.
pub fn read_zip(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, BundleError> {
    if bytes.is_empty() {
        return Err(BundleError::malformed(WHOLE_FILE, "the file is empty"));
    }
    if !(bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06")) {
        return Err(BundleError::malformed(WHOLE_FILE, "it is not a .gorbundle (ZIP) file: the first bytes are wrong"));
    }
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|e| {
        BundleError::malformed(WHOLE_FILE, format!("the ZIP directory cannot be read (truncated or damaged): {e}"))
    })?;
    let declared = declared_entry_count(bytes);
    let count = (archive.len() as u64).max(declared.unwrap_or(0));
    if count > MAX_ENTRIES {
        return Err(BundleError::TooLarge { what: "the number of bundle entries".into(), limit: MAX_ENTRIES, found: count });
    }

    // The archive library keeps one entry per name, so duplicates would vanish
    // silently: compare the directory's own count with what was read.
    if let Some(declared) = declared
        && declared != archive.len() as u64
    {
        let path = duplicate_name(bytes).unwrap_or_else(|| WHOLE_FILE.to_string());
        return Err(BundleError::UnsafePath {
            path,
            reason: format!(
                "the ZIP directory lists {declared} entries but only {} distinct names: a name appears twice",
                archive.len()
            ),
        });
    }

    // Pass 1: names and declared sizes, without inflating anything.
    let mut names: Vec<(String, u64)> = Vec::with_capacity(archive.len());
    let mut total = 0u64;
    for i in 0..archive.len() {
        let entry = archive
            .by_index_raw(i)
            .map_err(|e| BundleError::malformed(WHOLE_FILE, format!("entry #{} cannot be read: {e}", i + 1)))?;
        let name = entry.name().to_string();
        if entry.is_dir() || name.ends_with('/') {
            return Err(BundleError::UnsafePath { path: name, reason: "directory entries are not part of the format".into() });
        }
        if !is_safe_relative_path(&name) {
            return Err(BundleError::UnsafePath {
                path: name,
                reason: "it is absolute, contains '..', a backslash, a drive letter or another character that is not \
                         portable"
                    .into(),
            });
        }
        if entry.encrypted() {
            return Err(BundleError::UnsafePath { path: name, reason: "encrypted entries are not part of the format".into() });
        }
        if !matches!(entry.compression(), CompressionMethod::Stored | CompressionMethod::Deflated) {
            return Err(BundleError::malformed(name, "it uses a compression method other than deflate"));
        }
        let size = entry.size();
        if size > MAX_ENTRY_BYTES {
            return Err(BundleError::TooLarge { what: format!("'{name}'"), limit: MAX_ENTRY_BYTES, found: size });
        }
        total = total.saturating_add(size);
        if total > MAX_TOTAL_BYTES {
            return Err(BundleError::TooLarge {
                what: "the bundle's uncompressed contents".into(),
                limit: MAX_TOTAL_BYTES,
                found: total,
            });
        }
        names.push((name, size));
    }
    if let Some((first, second)) = find_case_collision(names.iter().map(|(n, _)| n.as_str())) {
        let reason = if first == second {
            "the name appears twice".to_string()
        } else {
            format!("it differs from '{first}' only by letter case, so one would overwrite the other on Windows and macOS")
        };
        return Err(BundleError::UnsafePath { path: second.to_string(), reason });
    }

    // Pass 2: inflate, each entry limited to its declared size.
    let mut files = BTreeMap::new();
    for (i, (name, size)) in names.into_iter().enumerate() {
        let damaged = |detail: String| BundleError::malformed(name.clone(), format!("its compressed data is damaged ({detail})"));
        let entry = archive.by_index(i).map_err(|e| damaged(e.to_string()))?;
        let mut out = Vec::with_capacity(usize::try_from(size.min(1 << 20)).unwrap_or(0));
        let mut limited = entry.take(size + 1);
        limited.read_to_end(&mut out).map_err(|e| damaged(e.to_string()))?;
        if out.len() as u64 != size {
            return Err(damaged(format!("it inflates to {} bytes but the archive declares {size}", out.len())));
        }
        files.insert(name, out);
    }
    Ok(files)
}

fn le16(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?)))
}
fn le32(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?)))
}
fn le64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// Position of the end-of-central-directory record.
fn eocd_position(bytes: &[u8]) -> Option<usize> {
    let from = bytes.len().saturating_sub(22 + 65_535);
    (from..=bytes.len().checked_sub(22)?).rev().find(|&i| &bytes[i..i + 4] == b"PK\x05\x06")
}

/// The number of entries the ZIP directory itself declares (zip64 aware).
fn declared_entry_count(bytes: &[u8]) -> Option<u64> {
    let eocd = eocd_position(bytes)?;
    let count = le16(bytes, eocd + 10)?;
    if count != 0xFFFF {
        return Some(count);
    }
    let locator = eocd.checked_sub(20)?;
    if bytes.get(locator..locator + 4)? != b"PK\x06\x07" {
        return None;
    }
    let record = usize::try_from(le64(bytes, locator + 8)?).ok()?;
    if bytes.get(record..record + 4)? != b"PK\x06\x06" {
        return None;
    }
    le64(bytes, record + 32)
}

/// The first name that occurs twice in a non-zip64 central directory.
fn duplicate_name(bytes: &[u8]) -> Option<String> {
    let eocd = eocd_position(bytes)?;
    let count = le16(bytes, eocd + 10)?;
    let mut at = usize::try_from(le32(bytes, eocd + 16)?).ok()?;
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..count {
        if bytes.get(at..at + 4)? != b"PK\x01\x02" {
            return None;
        }
        let n = usize::try_from(le16(bytes, at + 28)?).ok()?;
        let m = usize::try_from(le16(bytes, at + 30)?).ok()?;
        let k = usize::try_from(le16(bytes, at + 32)?).ok()?;
        let name = String::from_utf8_lossy(bytes.get(at + 46..at + 46 + n)?).into_owned();
        if !seen.insert(name.clone()) {
            return Some(name);
        }
        at += 46 + n + m + k;
    }
    None
}
