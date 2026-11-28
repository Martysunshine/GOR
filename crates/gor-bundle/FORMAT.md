# GOR bundle format, version 1

A `.gorbundle` file lets a second person inspect the evidence of a run, or of a
baseline/variant comparison, offline. It is a ZIP archive with deterministic
content: the same inputs give byte-identical bundles. Implemented by the
`gor-bundle` crate (`export_run`, `export_comparison`, `import_bundle`,
`materialise_pack`, `rerun`).

## Container

* ZIP, deflate, entries sorted by path (bytewise), every entry's timestamp
  `1980-01-01 00:00:00`, permissions `0644`, no extra fields, no comment.
* Entry names are `/`-separated relative paths. No `..`, no absolute path, no
  backslash, no drive letter, no control character, no directory entries, no two
  names equal after case folding.
* There are no wall-clock timestamps and no absolute paths anywhere in the bundle.
* Stable across format versions: the ZIP container, `bundle.json` (with its
  `format_version` field) and `SHA256SUMS`. A reader reads `format_version`
  first and refuses a version it does not know (`UnsupportedFormat`).

## Layout

```
bundle.json                          BundleManifest (below)
SHA256SUMS                           "<sha256>  <path>\n" for every other file, sorted
scenario/<revision_id>.json          gor_scenario::Revision (omitted for the installed baseline)
profiles/<profile_id>/<hash12>.json  vehicle profile versions used (hash12 = first 12 hex of the content hash)
runs/<role>/manifest.json            gor_sim::RunRecord::to_files, role = baseline | variant (comparison) or run
runs/<role>/events.jsonl
runs/<role>/observations.jsonl
runs/<role>/states.jsonl
runs/<role>/summary.json
metrics/<role>.csv                   gor_analysis::metrics_csv of that run
comparison/comparison.json           canonical gor_analysis::Comparison (comparison bundles only)
objects.json                         original pack-relative path -> sha256, size
objects/<sha256>                     content-addressed copies of the exercise pack files
                                     (manifest.json, world.json, terrain chunks)
ASSUMPTIONS.md                       model assumptions, authored outages, fictional profiles, what is NOT modelled
ATTRIBUTION.md                       sources (an authored exercise is fictional; real terrain lists its credit)
report.html                          self-contained offline report
```

### `bundle.json`

`format_version` (1), `bundle_kind` (`run` | `comparison`), `model_version`,
`tick_ms`, `units` (`time: tick`, `distance: um`, `energy: uJ`,
`length_precision: mm`), `engine_build_id` (`gor_core::build_id`, not part of any
canonical digest), `exercise` (`id`, `title`, `kind`, `base_hash`,
`content_hash` of the carried pack), `revisions` (`role`, `revision_id`,
`base_hash`, `file`), `runs` (`role`, `run_id`, `dir`, `manifest_hash`,
`event_digest`, `revision_id`, `metrics_file`), `profiles` (`id`, `hash`,
`file`), `assets` (index file, object directory, counts, total bytes),
`comparison` (`file` or null), `indicative_label`, `generated_by`.

### `report.html`

One file, all CSS, JavaScript and data inline, no request of any kind (no `src`
or `href` attribute, no URL). It shows the indicative label, the three answers
of the final demonstration (why an inspection was missed with segment and first
blocked tick; what was recorded while the service was unavailable; when those
observations reached the dashboard, with capture and delivery ticks), both runs'
metrics with deltas, the comparison inputs, a time scrubber over the recorded
states with an SVG plan view (closed segments red), an observation table that
highlights rows at the scrubbed tick, a filterable event list, and the
checksums. Text from the run is HTML-escaped. Long runs are sampled for the
scrubber (at most 20 000 ticks) and tables are capped at 5 000 rows per run; the
`runs/` files are always complete.

## Import rules (all-or-nothing)

Import returns either a complete `ImportedBundle` or the first error, naming the
failing file. In this order:

1. Archive: not empty, ZIP magic, at most 100 000 entries, each entry at most
   256 MiB and all together at most 512 MiB **declared** (checked before
   inflating; each entry is then read through a limit equal to its declared
   size), safe unique names, no duplicate names.
2. `SHA256SUMS` is well formed; every other entry is listed (else `UnsafePath`),
   every listed entry exists (else `MissingFile`), every SHA-256 matches (else
   `ChecksumMismatch`). Damaged compressed data is reported as `Malformed` for
   that entry.
3. `bundle.json` format version, schema and units.
4. Each run passes `RunRecord::from_files` (`RunInvalid`) and agrees with
   `bundle.json`; its metrics CSV equals a fresh recomputation.
5. Revisions parse and match their entries and the exercise base; profiles hash
   to the version named; the stored comparison equals a fresh
   `Comparison::new(baseline, variant)`.
6. The carried exercise files are exactly one pack: manifest, assets (size and
   SHA-256) and content hash verify.
7. No file is left unclaimed by `bundle.json`.

Checksums detect damage, not forgery: someone who edits a file and
`SHA256SUMS` together passes them, and the run record checks cannot see an edit
that also recomputes the summary. Only a rerun can.

## Compatibility and "reproduced"

A bundle recorded under another `model_version` imports and displays, but
`rerun` returns `NotAttempted { "incompatible conditions ..." }`. `rerun`
rebuilds the pack from `objects/`, verifies it, replays each run's revision on
the baseline, re-executes the run and compares every event, observation, state
and summary: only an exact match is `Reproduced`.
