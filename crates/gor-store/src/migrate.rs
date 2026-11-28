//! Reading revision files of any schema this build knows, in memory.
//!
//! [`revision`] never writes. A legacy file is migrated to the current
//! [`Revision`] and every difference is reported as a [`MigrationNotice`]; the
//! file on disk is only rewritten when the caller explicitly asks
//! ([`crate::Store::upgrade_in_place`]), and then the original bytes are kept.
//!
//! | Schema | Marker | Status |
//! | --- | --- | --- |
//! | 1 | `"schema_version": 1` | current; read by `gor_scenario::Revision::from_json` |
//! | 0 | `"version": 0` | legacy pre-release draft layout, migrated below |
//! | anything else | | [`StoreError::UnsupportedSchema`], file untouched |
//!
//! ## Legacy v0 revision
//!
//! ```json
//! {"version":0,"id":"after-storm","parent":null,"base":"<64 hex>","name":"After storm",
//!  "edits":[{"op":"close_segment","cid":"c-004","segment":"seg-041"}, ...],
//!  "saved_at":"2026-03-14T09:26:53Z"}
//! ```
//!
//! Field renames, v0 → v1 (every other field is an error, never silently dropped):
//!
//! | v0 | v1 |
//! | --- | --- |
//! | `version: 0` | `schema_version: 1` |
//! | `id` | `revision_id` |
//! | `parent` (null or missing = none) | `parent` |
//! | `base` (required, non-empty) | `base_hash` |
//! | `name` | `label` |
//! | `edits` (list order is the order) | `commands` |
//! | `saved_at` | **dropped**, reported in a notice (revisions carry no timestamps) |
//! | edit `op` | `type`; `set_status` becomes `set_entity_status`, the rest keep their names |
//! | edit `cid` | `command_id` |
//! | `add_entity`: `entity` | `entity` (unchanged object) |
//! | `move_entity`: `entity`, `x_mm`, `y_mm`, `yaw` (optional, millidegrees) | `entity_id`, `pos: {x_mm, y_mm}`, `yaw_mdeg` |
//! | `remove_entity`, `set_status`: `entity` | `entity_id` |
//! | `close_segment`, `reopen_segment`: `segment` | `segment_id` |
//! | `terrain_patch`: `footprint: {cx_mm, cy_mm, radius_mm, delta_mm, falloff}` | `footprint: {center: {x_mm, y_mm}, radius_mm, delta_mm, falloff}` |
//! | `terrain_patch`: `changes: [{i, j, old, new}]` | `changes: [{ix: {i, j}, old_q, new_q}]` |

use crate::error::StoreError;
use gor_scenario::{REVISION_SCHEMA_VERSION, Revision, RevisionError};
use serde_json::{Map, Value};
use std::path::Path;

/// The legacy schema this module migrates.
pub const LEGACY_V0: u32 = 0;

/// What the operator should be told about a migration done in memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MigrationNotice {
    /// The record concerned: the revision ID, or the file path when known.
    pub record: String,
    pub from_schema: u32,
    pub to_schema: u32,
    pub message: String,
}

/// Open the bytes of a revision file of any known schema.
///
/// Errors name `<in memory>` as the path; the store's own calls name the file.
pub fn revision(bytes: &[u8]) -> Result<(Revision, Vec<MigrationNotice>), StoreError> {
    revision_at(Path::new("<in memory>"), bytes)
}

/// [`revision`], naming `path` in every error and notice.
pub fn revision_at(
    path: &Path,
    bytes: &[u8],
) -> Result<(Revision, Vec<MigrationNotice>), StoreError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|e| StoreError::corrupt(path, format!("not UTF-8 text: {e}")))?;
    let value: Value = serde_json::from_str(text)
        .map_err(|e| StoreError::corrupt(path, format!("not readable JSON: {e}")))?;
    let Some(object) = value.as_object() else {
        return Err(StoreError::corrupt(
            path,
            "the top level is not a JSON object",
        ));
    };

    if let Some(schema) = object.get("schema_version") {
        let found = whole_number(path, "schema_version", schema)?;
        if found != u64::from(REVISION_SCHEMA_VERSION) {
            return Err(unsupported(path, found));
        }
        require_base(path, object, "base_hash")?;
        let revision = Revision::from_json(text).map_err(|e| map_revision_error(path, e))?;
        return Ok((revision, Vec::new()));
    }
    if let Some(version) = object.get("version") {
        let found = whole_number(path, "version", version)?;
        if found != u64::from(LEGACY_V0) {
            return Err(unsupported(path, found));
        }
        return migrate_v0(path, object);
    }
    Err(StoreError::corrupt(
        path,
        "it has neither a schema_version (current) nor a version (legacy) field, so it is not a revision",
    ))
}

/// The schema number a revision file declares, without parsing the rest.
/// Used to name unsupported files and to decide whether a file is legacy.
pub fn declared_schema(bytes: &[u8]) -> Option<u64> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let object = value.as_object()?;
    object
        .get("schema_version")
        .or_else(|| object.get("version"))
        .and_then(Value::as_u64)
}

fn unsupported(path: &Path, found: u64) -> StoreError {
    StoreError::UnsupportedSchema {
        path: path.to_path_buf(),
        found,
        supported: REVISION_SCHEMA_VERSION,
    }
}

fn whole_number(path: &Path, field: &str, value: &Value) -> Result<u64, StoreError> {
    value
        .as_u64()
        .ok_or_else(|| StoreError::corrupt(path, format!("{field} is not a whole number")))
}

fn require_base(path: &Path, object: &Map<String, Value>, field: &str) -> Result<(), StoreError> {
    match object.get(field) {
        Some(Value::String(s)) if !s.is_empty() => Ok(()),
        _ => Err(StoreError::MissingBase {
            path: path.to_path_buf(),
        }),
    }
}

pub(crate) fn map_revision_error(path: &Path, e: RevisionError) -> StoreError {
    match e {
        RevisionError::UnknownSchema { found, supported } => StoreError::UnsupportedSchema {
            path: path.to_path_buf(),
            found: u64::from(found),
            supported,
        },
        RevisionError::MissingBase => StoreError::MissingBase {
            path: path.to_path_buf(),
        },
        other => StoreError::corrupt(path, other.to_string()),
    }
}

// ---------------------------------------------------------------------------
// v0 -> v1
// ---------------------------------------------------------------------------

/// Take `field` out of `object`, or fail naming where it was expected.
fn take(
    path: &Path,
    object: &mut Map<String, Value>,
    field: &str,
    context: &str,
) -> Result<Value, StoreError> {
    object
        .remove(field)
        .ok_or_else(|| StoreError::corrupt(path, format!("{context} has no '{field}'")))
}

fn reject_leftovers(
    path: &Path,
    object: &Map<String, Value>,
    context: &str,
) -> Result<(), StoreError> {
    match object.keys().next() {
        None => Ok(()),
        Some(extra) => Err(StoreError::corrupt(
            path,
            format!("{context} has a field '{extra}' that legacy schema 0 does not define"),
        )),
    }
}

fn migrate_v0(
    path: &Path,
    source: &Map<String, Value>,
) -> Result<(Revision, Vec<MigrationNotice>), StoreError> {
    let mut old = source.clone();
    old.remove("version");
    let saved_at = old.remove("saved_at");
    require_base(path, &old, "base")?;

    let id = take(path, &mut old, "id", "the revision")?;
    let base = take(path, &mut old, "base", "the revision")?;
    let name = take(path, &mut old, "name", "the revision")?;
    let parent = old.remove("parent").unwrap_or(Value::Null);
    let edits = match take(path, &mut old, "edits", "the revision")? {
        Value::Array(a) => a,
        _ => return Err(StoreError::corrupt(path, "'edits' is not a list")),
    };
    reject_leftovers(path, &old, "the revision")?;

    let mut commands = Vec::with_capacity(edits.len());
    for (index, edit) in edits.into_iter().enumerate() {
        commands.push(migrate_edit(path, index, edit)?);
    }

    let mut new = Map::new();
    new.insert(
        "schema_version".into(),
        Value::from(REVISION_SCHEMA_VERSION),
    );
    new.insert("revision_id".into(), id.clone());
    new.insert("parent".into(), parent);
    new.insert("base_hash".into(), base);
    new.insert("label".into(), name);
    new.insert("commands".into(), Value::Array(commands));
    let text = Value::Object(new).to_string();
    let revision = Revision::from_json(&text).map_err(|e| match map_revision_error(path, e) {
        StoreError::Corrupt { path, detail } => StoreError::Corrupt {
            path,
            detail: format!("after migrating from legacy schema 0: {detail}"),
        },
        other => other,
    })?;

    let record = match id.as_str() {
        Some(s) => format!("revision '{s}' ({})", path.display()),
        None => path.display().to_string(),
    };
    let mut notices = vec![MigrationNotice {
        record: record.clone(),
        from_schema: LEGACY_V0,
        to_schema: REVISION_SCHEMA_VERSION,
        message: format!(
            "migrated in memory from legacy schema {LEGACY_V0} to {REVISION_SCHEMA_VERSION} ({} edits); the file was not changed",
            revision.commands.len()
        ),
    }];
    if let Some(stamp) = saved_at {
        let shown = stamp
            .as_str()
            .map_or_else(|| stamp.to_string(), str::to_string);
        notices.push(MigrationNotice {
            record,
            from_schema: LEGACY_V0,
            to_schema: REVISION_SCHEMA_VERSION,
            message: format!("dropped saved_at '{shown}': revisions carry no timestamps, edit order is the list order"),
        });
    }
    Ok((revision, notices))
}

fn migrate_edit(path: &Path, index: usize, edit: Value) -> Result<Value, StoreError> {
    let context = format!("edits[{index}]");
    let Value::Object(mut old) = edit else {
        return Err(StoreError::corrupt(
            path,
            format!("{context} is not an object"),
        ));
    };
    let op = match take(path, &mut old, "op", &context)? {
        Value::String(s) => s,
        _ => {
            return Err(StoreError::corrupt(
                path,
                format!("{context}: 'op' is not text"),
            ));
        }
    };
    let cid = take(path, &mut old, "cid", &context)?;
    let context = format!("edits[{index}] ({op})");

    let mut new = Map::new();
    let v1_type = match op.as_str() {
        "set_status" => "set_entity_status",
        "add_entity" | "move_entity" | "remove_entity" | "close_segment" | "reopen_segment"
        | "terrain_patch" => &op,
        other => {
            return Err(StoreError::corrupt(
                path,
                format!(
                    "edits[{index}] has the operation '{other}', which legacy schema 0 does not define"
                ),
            ));
        }
    };
    new.insert("type".into(), Value::from(v1_type));
    new.insert("command_id".into(), cid);

    match op.as_str() {
        "add_entity" => {
            new.insert("entity".into(), take(path, &mut old, "entity", &context)?);
        }
        "move_entity" => {
            new.insert(
                "entity_id".into(),
                take(path, &mut old, "entity", &context)?,
            );
            let x = take(path, &mut old, "x_mm", &context)?;
            let y = take(path, &mut old, "y_mm", &context)?;
            let mut pos = Map::new();
            pos.insert("x_mm".into(), x);
            pos.insert("y_mm".into(), y);
            new.insert("pos".into(), Value::Object(pos));
            if let Some(yaw) = old.remove("yaw")
                && !yaw.is_null()
            {
                new.insert("yaw_mdeg".into(), yaw);
            }
        }
        "remove_entity" => {
            new.insert(
                "entity_id".into(),
                take(path, &mut old, "entity", &context)?,
            );
        }
        "set_status" => {
            new.insert(
                "entity_id".into(),
                take(path, &mut old, "entity", &context)?,
            );
            new.insert("status".into(), take(path, &mut old, "status", &context)?);
        }
        "close_segment" | "reopen_segment" => {
            new.insert(
                "segment_id".into(),
                take(path, &mut old, "segment", &context)?,
            );
        }
        "terrain_patch" => {
            let Value::Object(mut fp) = take(path, &mut old, "footprint", &context)? else {
                return Err(StoreError::corrupt(
                    path,
                    format!("{context}: 'footprint' is not an object"),
                ));
            };
            let fctx = format!("{context} footprint");
            let mut footprint = Map::new();
            let mut center = Map::new();
            center.insert("x_mm".into(), take(path, &mut fp, "cx_mm", &fctx)?);
            center.insert("y_mm".into(), take(path, &mut fp, "cy_mm", &fctx)?);
            footprint.insert("center".into(), Value::Object(center));
            footprint.insert("radius_mm".into(), take(path, &mut fp, "radius_mm", &fctx)?);
            footprint.insert("delta_mm".into(), take(path, &mut fp, "delta_mm", &fctx)?);
            footprint.insert("falloff".into(), take(path, &mut fp, "falloff", &fctx)?);
            reject_leftovers(path, &fp, &fctx)?;
            new.insert("footprint".into(), Value::Object(footprint));

            let Value::Array(changes) = take(path, &mut old, "changes", &context)? else {
                return Err(StoreError::corrupt(
                    path,
                    format!("{context}: 'changes' is not a list"),
                ));
            };
            let mut migrated = Vec::with_capacity(changes.len());
            for (k, change) in changes.into_iter().enumerate() {
                let cctx = format!("{context} changes[{k}]");
                let Value::Object(mut c) = change else {
                    return Err(StoreError::corrupt(
                        path,
                        format!("{cctx} is not an object"),
                    ));
                };
                let mut ix = Map::new();
                ix.insert("i".into(), take(path, &mut c, "i", &cctx)?);
                ix.insert("j".into(), take(path, &mut c, "j", &cctx)?);
                let mut out = Map::new();
                out.insert("ix".into(), Value::Object(ix));
                out.insert("old_q".into(), take(path, &mut c, "old", &cctx)?);
                out.insert("new_q".into(), take(path, &mut c, "new", &cctx)?);
                reject_leftovers(path, &c, &cctx)?;
                migrated.push(Value::Object(out));
            }
            new.insert("changes".into(), Value::Array(migrated));
        }
        _ => unreachable!("the operation was checked above"),
    }
    reject_leftovers(path, &old, &context)?;
    Ok(Value::Object(new))
}
