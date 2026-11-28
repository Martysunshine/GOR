# Decisions log

Where the briefs leave a value or a reading open, the decision is recorded here once, with the
acceptance-registry rows (`docs/ACCEPTANCE.md`) it settles. Tests assert these values. Changing one
means editing this file, the tests and, where noted, bumping `MODEL_VERSION`.

| # | Question | Decision | Rows |
| --- | --- | --- | --- |
| D-01 | Size of "one stored height increment" | 0.1 m (`ChunkSpec::z_quantum_mm = 100`) for Ridge Road. Elevations are stored as integer increments; landmarks sit on sample nodes, so their elevation is a stored value, not an interpolation. | A1-2b |
| D-02 | Which sides the hill and valley must appear on | Declared by `fixtures/orientation/valley-yard.json`: Mast Hill north-east of the Valley Yard gate, Low Ford south-west. | A1-2c |
| D-03 | "The one orientation fixture" | The Valley Yard area of the Ridge Road pack plus `fixtures/orientation/valley-yard.json`. There is no separate tiny pack; small worlds for unit tests are built in code. | A1-6c |
| D-04 | Which pack the integrity test damages | Both: the atlas pack and the exercise pack, each in a copy. "Available remedy" = restore the pack from the release archive or a clean checkout; the message says the installed copy was not modified. | A1-5 |
| D-05 | "A host lacking a working 3D backend" | Any host where the 3D worker cannot start, initialise OpenGL, load MuJoCo, or answer in time. The 2D UI does not use OpenGL (eframe on wgpu/DirectX 12, with wgpu's software adapter as a fallback), so it is unaffected. Exercised on the demo laptop with forced faults (`GOR_3D_FAULT`); a truly GPU-less host is a manual check. | A1-4 |
| D-06 | Route-length tolerance | Polyline length within **1 mm** of 80,000 m (`route_length_tolerance_um = 1000`). Coordinate precision 1 mm. Chainage is planimetric. | A2-1c, B2-1e |
| D-07 | Run length of fixture F1 | 25 ticks (states 0…25). See `docs/TICK_SEMANTICS.md` §7. Overflow and undelivered are disjoint counts. | A3-1e |
| D-08 | "Stationary test equipment" and which draw | A vehicle with task `Stationary` (`depart_tick = none`) draws its **idle** power; the fixture uses a 60 W idle draw. Declared tolerance: **zero** (exact integer µJ). | A3-2 |
| D-09 | Draw and captures while paused by an outage | Idle draw for every paused interval; no observations while paused. With `[10, 25)`: 15 paused intervals (ticks 10–24). | A3-4b, A3-4c |
| D-10 | Weather effect | Fictional, documented: rain multiplies inspection dwell by 1.5, rounded up; the extra ticks are logged as `delay.assumption` / `weather_rain`. | B3-5c |
| D-11 | Buffer bound | `buffer_limit` 0…10,000. | B3-P6 |
| D-12 | Engine pause vs "playback pause is not a domain event" | Both hold: `RunController` in the headless engine implements pause / resume / step; pausing changes only *when* ticks are computed, never *what* they contain, and is never written to the event log. | B3-2a, X-11 |
| D-13 | "Canonical edited state" of a revision | `World::state_hash`: terrain samples and every route, path, entity, stop, landmark and closure. It excludes revision IDs, command IDs, titles and timestamps, so the same edits made in the UI and in a fixture give the same hash. New entity IDs are deterministic (`<kind>-<n>`, smallest unused `n`). | A2-5a, A2-7e |
| D-14 | Name of the building deleted at Valley Yard | Entity `vy-vacant-house`, displayed "Vacant house" (the briefs' "vacant building", "damaged building" and "house" are this object). | A2-2e, A2-6c, B2-3b |
| D-15 | Demonstration revision | The three-minute demo and the final question use **"After storm"** (tower toppled, vacant house removed, debris added, Valley Yard segment `seg-041` closed, terrain patch raised). | A4-14, U-4 |
| D-16 | Physics variability between builds | Nothing read back from MuJoCo enters canonical state, so canonical digests have no physics tolerance. The only numeric comparison is 3D read-back vs snapshot position (tolerance ≤ 1 mm after rounding) and ray heights vs stored samples (≤ one increment); the container runs the MuJoCo-backed `gor-physics` tests in a build stage, while the runtime image stays MuJoCo-free. | A3-6f, A4-3b |
| D-17 | "CI-only checks" | There is no CI service (no `.github/` automation by owner rule). The release notes distinguish *physical laptop* evidence (L3, M) from *automated / container* evidence (L1, L2, L4). | A4-21 |
| D-18 | Release notes vs tag | The candidate is tagged, the matrix runs on a build made from the tag, and the release notes (with package hashes) are committed immediately after, referencing the tag. | A4-18, A4-19e |
| D-19 | Performance thresholds | Cached startup ≤ 30 s and 2D/3D view switch ≤ 1 s are reported as pass/fail in `perf.json`; a miss is shown, explained and listed as an outstanding failure, not hidden. Peak memory and jump timings are recorded without a threshold. | A1-1c, A4-7 |
| D-20 | "Network crate" deny-list (offline by construction) | `gor` and `gor-headless` must not depend on: `reqwest`, `ureq`, `hyper`, `curl`, `isahc`, `attohttpc`, `surf`, `tungstenite`, `tokio-tungstenite`, `native-tls`, `rustls`, `openssl`. Checked with `cargo tree`. Only `tools/` (Python, run once, outside the app) touches the network. | X-16 |
| D-21 | Scope wording in the product | The product text scan (`X-25`) covers the shipped binaries' strings, assets and user docs, with an allow-list for the one scope statement that names what is excluded. `docs/background/` is design history and is not packaged. | U-5c, X-25 |
| D-22 | "Select area" for real-terrain packs | `gor.exe` stays network-free. Selecting an area shows the exact `tools/area-prep` command with the bounding box filled in, to be run once with network; the resulting pack then opens offline. | R-2a, R-2b |
| D-23 | Origin of the "indicative" label | Requirement LEG-003 in `docs/background/System requirements…md` ("results are indicative and not validated for operational planning"), carried into this build. | X-22–X-24 |
| D-24 | Legacy fixture for migration | A v1 session/revision fixture is frozen in Stage 1–2; Stage 4 ships one real v1→v2 migration with an operator-visible notice. | A4-2c, B1-1b |
| D-25 | What a revision's commands are relative to | **Full list from the installed baseline.** A revision file is self-contained: `replay(baseline)` rebuilds it, so a missing parent revision can never prevent reopening. `parent` is kept for history and "Compare with parent" only. A branch copies the common prefix. | A2-5, A2-7 |
| D-26 | New entity IDs | `<kind-key>-<n>` with the smallest unused `n` starting at 1 (e.g. `debris-1`, `utility_tower-1`); `_` is a legal ID character. | A2-7e |
