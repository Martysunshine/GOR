# GOR — acceptance registry

**Next unfinished acceptance test:** `A1-1a` — Stage 1, fresh offline launch: the atlas opens with networking disabled.

State of this registry: created 2026-11-28, before any code exists. All 367 rows are `unverified`.

## 1. How to use this file

This is the single list of every observable condition the GOR build must meet. The conditions come from the four stage briefs (`docs/briefs/01…04`), the approved build plan and the project owner's binding requirements. Each condition has a stable ID. Stage reports (`docs/STATUS.md`), commits and reviews refer to rows by ID.

### Reading a row

| Column | Meaning |
| --- | --- |
| ID | Stable identifier. `A<n>-<k>` = row `k` of brief `0<n>`'s acceptance table, with a letter for each separately checkable condition; numbers past the table's last row are that brief's reference-exercise, handoff, workflow, demonstration and release items. `B<n>` = build steps of brief `0<n>` (`0` build outcome or prerequisite paragraph, `D` design decision, `C` data contract, `P` profile section, digit = step number). `U` owner requirement; `R` realism track; `X` cross-cutting plan rule. |
| Requirement | One condition a tester can decide pass or fail on. "(plan)" marks a detail that comes from the build plan and not from the brief. |
| Required evidence | The evidence levels that must **all** exist before the row can pass (`+` means "and"). |
| Test / command | The exact test name or command that produces the evidence. `TBD` until the test is written. |
| Achieved | The levels for which evidence exists so far, with where it was produced. `—` means none. |
| Status | `unverified`, `pass` or `fail`. |

### Rules

1. A row is `pass` only when evidence exists at **every** level in its Required evidence column, produced by the named test or command on the build being reported.
2. Evidence at some but not all required levels is written in Achieved, and the row stays `unverified`.
3. `fail` means the test ran and the condition did not hold.
4. A row that cannot be tested stays `unverified`. It is never marked `pass` by argument, by reading code or by a substitute check. This includes the native 3D viewer on any host where the live test has not run.
5. IDs are never renumbered or reused. A new condition gets a new ID.
6. The pointer at the top names the first row, in the walking order below, that is not `pass` and still lacks evidence at a level the build agent can produce (`L1`–`L4`). A row that waits only on `M` does not hold the pointer; it stays `unverified` and is listed in section 13.

### Evidence levels

| Level | Evidence |
| --- | --- |
| `L1` | Headless domain test: `cargo test`, no window, no UI. |
| `L2` | The real egui screens driven widget by widget in automated UI tests (egui_kittest). |
| `L3` | The real native window on the demo laptop (ASUS Zenbook UX3402ZA, Windows 11 Home), driven by the scripted self-test, with captured frames that were inspected. |
| `L4` | Headless Linux container: `docker run --network none`. |
| `M` | Manual check by a person, following a numbered checklist step in section 13. Written `M (C1)` … `M (C4)`. |

- `L1 (record)` marks a row whose condition is the content of a file (README, manifest, status report, release notes, performance record). Its evidence is an automated check that reads the file and asserts the stated content. None of the five levels names document inspection, so these rows are mapped to `L1` and marked.
- `L4` needs the Docker daemon, which was stopped when the plan was written. While it cannot start, no `L4` evidence exists and every row that requires `L4` stays `unverified`.
- A lower level never substitutes for a higher one.

### Stage gates and walking order

| Gate | Rows, in walking order |
| --- | --- |
| Stage 1 | A1 → U-1, U-2 → B1 (except B1-D2a, B1-D4b) → X rows tagged `S1` or `S1+` → R-1 |
| Stage 2 | A2 → B2, B1-D2a → R-2, R-4, R-5 (only after everything earlier in this line is done) |
| Stage 3 | A3 → U-3 → B3, B1-D4b → X rows tagged `S3` → R-3a |
| Stage 4 | A4 → U-4 → B4 → X rows tagged `S4` → R-3b, R-3c |
| Every gate | U-5, U-6 and the X rows tagged `S1+` are checked again; their status reflects the latest gate. |

Tags on U and X rows: `S1`, `S3`, `S4` = the first gate at which the row must hold. `S1+` = must hold at Stage 1 and at every later gate. Rows the plan builds in its Stage 0 (bootstrap, G0 spike, contracts) are gated with Stage 1.

---

## 2. A1 — Brief 01 acceptance: regional atlas and 3D foundation

### 2.1 Acceptance table

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| A1-1a | Fresh offline launch: with networking disabled and the demo installed, the app starts and the atlas opens (headless: the atlas pack loads). | L3 + L4 + M (C1) | TBD | — | unverified |
| A1-1b | Fresh offline launch: under the same conditions the Ridge Road exercise opens (headless: the exercise pack loads). | L3 + L4 + M (C1) | TBD | — | unverified |
| A1-1c | Cached startup is measured on the demo laptop and recorded in seconds against the 30-second MAP-002 target. | L3 | TBD | — | unverified |
| A1-2a | View agreement: with a named landmark selected, the 2D view and the 3D view both show that same landmark ID as selected. | L2 + L3 | TBD | — | unverified |
| A1-2b | View agreement: the landmark's elevation read back from the 3D scene agrees with the fixture value within one stored height increment (plan: for each of the three landmarks). | L1 + L3 | TBD | — | unverified |
| A1-2c | View agreement: the valley and the hill appear on the sides the orientation fixture declares, in the 2D view and in the 3D view. | L2 + L3 | TBD | — | unverified |
| A1-3 | Independent simulation: after 100 ticks with identical inputs, the UI and the CLI report the same canonical vehicle ID, the same route progress and the same tick. | L1 + L2 | TBD | — | unverified |
| A1-4a | Viewer fallback: on a host lacking a working 3D backend, the app shows a message that explains the failure. | L3 + M (C2) | TBD | — | unverified |
| A1-4b | Viewer fallback: on that host the 2D views still work and the headless command still runs. | L3 + L4 + M (C2) | TBD | — | unverified |
| A1-4c | Native 3D is recorded as verified only for hosts where the live 3D test passed; every other host is recorded as `unverified`. | L1 (record) | TBD | — | unverified |
| A1-5a | Offline data integrity: with one asset removed from a copy of a pack, opening the copy gives an error that names the missing asset (plan: checked for the atlas pack and for the exercise pack). | L1 + L2 | TBD | — | unverified |
| A1-5b | Offline data integrity: the same error states the available remedy. | L1 + L2 | TBD | — | unverified |
| A1-5c | Offline data integrity: the installed original pack is byte-identical before and after the test. | L1 | TBD | — | unverified |

### 2.2 Pass to Stage 2 (handoff items)

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| A1-6a | Working entry points: the desktop app and the headless command both start with the commands recorded in `README.md`. | L1 + L3 | TBD | — | unverified |
| A1-6b | The atlas manifest and the exercise manifest each carry a version. | L1 | TBD | — | unverified |
| A1-6c | One orientation fixture is committed. | L1 | TBD | — | unverified |
| A1-6d | The Stage 1 test output is recorded in the handoff report. | L1 (record) | TBD | — | unverified |
| A1-6e | The measured laptop startup (A1-1c) and the viewer status (A1-4c) are recorded in the handoff report. | L1 (record) | TBD | — | unverified |

---

## 3. B1 — Brief 01 build steps not covered by an A1 row

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| B1-0a | Build outcome: from a clean checkout, following only `README.md`, the app builds and launches. | L3 | TBD | — | unverified |
| B1-D1 | Decision 1: the atlas and editor are egui screens and the exercise 3D view is rendered by MuJoCo, all inside one application window; no second scene editor exists. | L3 | TBD | — | unverified |
| B1-D2a | Decision 2: the whole route is shown as one 2D polyline in the overview (checked on the 80 km route at the Stage 2 gate). | L2 | TBD | — | unverified |
| B1-D2b | Decision 2: run progress and saved positions are in exercise-wide coordinates — a saved position reads back identical whichever 3D neighbourhood is loaded. | L1 | TBD | — | unverified |
| B1-D3a | Decision 3 / G0 (plan): on the demo laptop the 3D worker renders a height field and a posed drone at 1280×800. | L3 | TBD | — | unverified |
| B1-D3b | G0 (plan): that frame appears in the app's 3D panel at ≥ 20 fps. | L3 | TBD | — | unverified |
| B1-D3c | G0 (plan): a click picks the right body at 100 % and at 200 % display scale. | L3 | TBD | — | unverified |
| B1-D3d | G0 (plan): `cargo test -p gor-physics` finds `mujoco.dll` from a clean target directory. | L1 | TBD | — | unverified |
| B1-D3e | Decision 3: the native-viewer proof is recorded with OS, hardware, launch command and observed result. | L1 (record) | TBD | — | unverified |
| B1-D3f | Decision 3: headless execution runs in Docker — the image builds and `docker run --rm --network none gor-headless smoke` exits 0. | L4 | TBD | — | unverified |
| B1-D4a | Decision 4: at the Stage 1 gate, Open and Preview of Ridge Road work (Edit, Run and Review are not required at this gate). | L2 | TBD | — | unverified |
| B1-D4b | Decision 4: Edit, Run and Review show the same scenario ID for the same scenario (checked at the Stage 3 gate). | L2 | TBD | — | unverified |
| B1-1a | Step 1: a minimal headless command exists — `gor-headless smoke` exits 0. | L1 + L4 | TBD | — | unverified |
| B1-1b | Step 1 (plan): a v1 session-save fixture is committed and frozen; it is the legacy fixture migrated in A4-2c. | L1 | TBD | — | unverified |
| B1-2a | Step 2: the atlas overview shows country outlines, water, labels and geographic relief (plan: shaded). | L2 | TBD | — | unverified |
| B1-2b | Step 2: the atlas manifest pins the Natural Earth extract (plan: v5.1.2, by commit) and records every input URL with its SHA-256. | L1 | TBD | — | unverified |
| B1-2c | Step 2: the overview includes Ukraine, Poland, Slovakia, Hungary, Romania, Moldova, Belarus and Russia. | L1 + L2 | TBD | — | unverified |
| B1-2d | Step 2: the cartographic view shows its date and its attribution. | L2 | TBD | — | unverified |
| B1-2e | Step 2: the layer panel states the source's boundary convention. | L2 | TBD | — | unverified |
| B1-2f | Step 2 (plan): the boundary variant is a config value — the default is `ne_10m_admin_0_countries_ukr`, and the Natural Earth de-facto and Poland point-of-view layers are bundled and can be switched to. | L1 + L2 | TBD | — | unverified |
| B1-2g | Step 2: the bundled relief asset is derived from an attributed regional Copernicus DEM overview and keeps a no-data mask and the source metadata; masked cells are never zero-filled. | L1 | TBD | — | unverified |
| B1-2h | Step 2: redistribution terms for the bundled relief are verified, and the required notices are in `ATTRIBUTION.md`. | L1 (record) | TBD | — | unverified |
| B1-2i | Step 2: the overview resolution is documented (plan: 60″ grid, 1920 × 840, ≈ 1.9 km N–S). | L1 (record) | TBD | — | unverified |
| B1-2j | Step 2: the on-screen relief label gives the resampled resolution and an acquisition/version label; it never shows the native sampling interval alone. | L2 | TBD | — | unverified |
| B1-3a | Step 3: the atlas pack manifest stores the map projection, bounds, attribution, acquisition/version and asset hashes. | L1 | TBD | — | unverified |
| B1-3b | Step 3: the exercise pack stores a synthetic height field, roads, object IDs and metric coordinates. | L1 | TBD | — | unverified |
| B1-3c | Step 3: each pack type has an independent loader — the atlas pack loads with no exercise pack present, and the exercise pack loads with no atlas pack present. | L1 | TBD | — | unverified |
| B1-3d | Step 3: "Open Ridge Road" loads the bundled exercise by its ID. | L2 | TBD | — | unverified |
| B1-3e | Step 3: a click on the atlas map only explores the atlas; it never opens, places or moves an exercise. | L2 | TBD | — | unverified |
| B1-3f | Step 3: a saved exercise contains no transformation to a geographic site (none in the Ridge Road pack, none in any saved revision of it). | L1 | TBD | — | unverified |
| B1-4a | Step 4: the orientation fixture tile contains an asymmetric hill, a low valley and three named landmarks. | L1 | TBD | — | unverified |
| B1-4b | Step 4: orientation test — local x is east, y is north, z is up, all in metres, checked against known fixture values. | L1 | TBD | — | unverified |
| B1-4c | Step 4: height-scale test — known fixture heights read back as their known values in metres. | L1 | TBD | — | unverified |
| B1-4d | Step 4: the editor and the physics scene use the same height samples (equal sample for sample). | L1 | TBD | — | unverified |
| B1-5a | Step 5: both views project one world snapshot (feature IDs, selection, frame of reference, tick) — every 3D frame carries the digest of the snapshot the 2D canvas shows (plan). | L2 + L3 | TBD | — | unverified |
| B1-5b | Step 5: camera updates are separate from simulation time — moving the camera changes neither the tick nor the canonical state. | L2 + L3 | TBD | — | unverified |
| B1-5c | Step 5: pause, step and reset controls are shown. | L2 | TBD | — | unverified |
| B1-5d | Step 5: reset returns the exercise to its tick-0 state. | L2 | TBD | — | unverified |
| B1-6a | Step 6: `README.md` gives the desktop launch command and the headless smoke command, as actually run. | L1 (record) | TBD | — | unverified |
| B1-6b | Step 6: `README.md` records the pinned model, fixture and asset versions. | L1 (record) | TBD | — | unverified |
| B1-6c | Step 6: a corrupt asset (bytes changed, hash mismatch) gives an actionable error — it names the asset and says what to do. | L1 + L2 | TBD | — | unverified |

Brief 01 statements covered by other rows and not repeated here:

- "Watch one inspection vehicle move across a small 3D terrain patch" → U-1.
- "A headless command must produce the same exercise state as the desktop app at a specified tick" → A1-3, U-2f.
- Decision 2, "load only a bounded section around the 3D camera" → A2-1d.
- Decision 3, forced viewer faults in the G0 spike → X-19.
- Step 1, "keep windowing dependencies out of its startup path" → X-15.
- Step 5, kinematic vehicle on a short authored path → U-1, A1-3. Pause and step behaviour → U-2d, U-2e.
- Step 6, "bundle all runtime assets required by the default demo" → A1-1a, A1-1b.
- Scope paragraph (RF emission, military platform profiles, tactical site selection, barrier-breach simulation stay out) → U-5c, X-25.

---

## 4. A2 — Brief 02 acceptance: editable corridor and scenario history

### 4.1 Acceptance table

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| A2-1a | Whole-road navigation: "jump to distance" 0 km, 40 km and 80 km each moves the view to the route point at that distance. | L2 + L3 | TBD | — | unverified |
| A2-1b | Whole-road navigation: after the jumps, "fit entire route" returns to the overview of the whole route. | L2 | TBD | — | unverified |
| A2-1c | Whole-road navigation: distances follow the route — the points reached are at 0 m, 40,000 m and 80,000 m measured along the route, within the recorded route-length tolerance. | L1 | TBD | — | unverified |
| A2-1d | Whole-road navigation: the editor never loads the entire corridor into the local physics scene (plan: at each jump `PhysicsScene::stats()` stays under a fixed, declared bound). | L1 + L3 | TBD | — | unverified |
| A2-2a | Edit consistency: after the changes, picking, rendering and collision queries identify the same set of surviving object IDs. | L1 + L3 | TBD | — | unverified |
| A2-2b | Edit consistency: the three still agree after undo. | L1 + L3 | TBD | — | unverified |
| A2-2c | Edit consistency: the three still agree after redo. | L1 + L3 | TBD | — | unverified |
| A2-2d | Edit consistency: the three still agree after reload. | L1 + L3 | TBD | — | unverified |
| A2-2e | Edit consistency: the deleted house leaves no invisible collider — a collision query over its former footprint hits nothing. | L1 + L3 | TBD | — | unverified |
| A2-3a | Chunk seam: before a brush edit, elevation is equal at every shared boundary sample of adjacent chunks. | L1 | TBD | — | unverified |
| A2-3b | Chunk seam: after a brush edit across a chunk boundary, elevation is still equal at every shared boundary sample. | L1 | TBD | — | unverified |
| A2-3c | Chunk seam: undo of the brush edit restores the original terrain hash. | L1 | TBD | — | unverified |
| A2-4a | Save failure: saving is interrupted after the temporary write; on restart the last committed revision still opens. | L1 + L2 | TBD | — | unverified |
| A2-4b | Save failure: after that interruption the original baseline hash is unchanged. | L1 | TBD | — | unverified |
| A2-5a | Reproducible branch: opening "After storm" reproduces the canonical edited state (plan: its canonical state hash equals the committed fixture's). | L1 + L2 | TBD | — | unverified |
| A2-5b | Reproducible branch: reapplying an edit with the same command ID does not duplicate the debris. | L1 | TBD | — | unverified |
| A2-5c | Reproducible branch: a revision with an unknown schema version is refused with an error that identifies the incompatible record. | L1 + L2 | TBD | — | unverified |
| A2-5d | Reproducible branch: a revision whose base is missing is refused with an error that identifies the incompatible record. | L1 + L2 | TBD | — | unverified |

### 4.2 Reference exercise (every step performed through the shipped UI)

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| A2-6a | "Ridge Road / Baseline" opens. | L2 | TBD | — | unverified |
| A2-6b | At the named Valley Yard stop, the tower is toppled. | L2 | TBD | — | unverified |
| A2-6c | The vacant building is deleted. | L2 | TBD | — | unverified |
| A2-6d | One debris pile is added. | L2 | TBD | — | unverified |
| A2-6e | The adjoining road segment is closed. | L2 | TBD | — | unverified |
| A2-6f | A patch that touches two terrain chunks is raised. | L2 | TBD | — | unverified |
| A2-6g | The result is saved as "After storm". | L2 | TBD | — | unverified |
| A2-6h | Both revisions ("Baseline" and "After storm") reopen. | L2 | TBD | — | unverified |
| A2-6i | The comparison view toggles the changed objects. | L2 | TBD | — | unverified |

### 4.3 Pass to Stage 3 (handoff items)

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| A2-7a | The two demo revisions ("Baseline", "After storm") are committed and immutable — a save never overwrites either. | L1 | TBD | — | unverified |
| A2-7b | A known route-length fixture is committed. | L1 | TBD | — | unverified |
| A2-7c | Serialized edit examples are committed and load. | L1 | TBD | — | unverified |
| A2-7d | The editor's smoke-test command is recorded and exits 0. | L2 | TBD | — | unverified |
| A2-7e | "After storm" can be authored entirely in the shipped UI (plan: the UI-authored result has the same canonical state hash as the committed fixture). | L2 + L3 | TBD | — | unverified |

---

## 5. B2 — Brief 02 build steps not covered by an A2 row

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| B2-0a | Start from Stage 1: the regional atlas stays available as a reference screen. | L2 | TBD | — | unverified |
| B2-0b | Start from Stage 1: authoring is in exercise-local metres — no edit record holds a geographic coordinate. | L1 | TBD | — | unverified |
| B2-C1a | Data contract, exercise base: it has a stable ID, content hash, schema version, synthetic elevation chunk manifest, route vertices and baseline entities. | L1 | TBD | — | unverified |
| B2-C1b | Data contract, exercise base: the installed base is immutable — its content hash is unchanged after any sequence of edits and saves. | L1 | TBD | — | unverified |
| B2-C2a | Data contract, entity: each has a stable ID, kind, local pose, shape or asset reference, and status. | L1 | TBD | — | unverified |
| B2-C2b | Data contract, entity: the kinds building, utility tower, depot, barrier and debris exist. | L1 | TBD | — | unverified |
| B2-C2c | Data contract, entity: each kind declares its supported statuses, and a status the kind does not declare is rejected. | L1 | TBD | — | unverified |
| B2-C3a | Data contract, route: it has an ID, ordered vertices and stable segment IDs, and cumulative distance is derived along the polyline in metres. | L1 | TBD | — | unverified |
| B2-C3b | Data contract, route: closures are saved against stable segment IDs. | L1 | TBD | — | unverified |
| B2-C4a | Data contract, revision: it has an ID, parent revision, base hash, ordered edits with unique command IDs, scenario label and schema version. | L1 | TBD | — | unverified |
| B2-C4b | Data contract, revision: edit order is preserved through save and reopen when two edits share a display timestamp. | L1 | TBD | — | unverified |
| B2-C5a | Data contract, terrain edit: it stores a bounded local area, a signed elevation delta in metres, the brush footprint and the exact sample changes. | L1 | TBD | — | unverified |
| B2-C5b | Data contract, terrain edit (plan): reopening a revision applies the stored samples and never re-evaluates the brush. | L1 | TBD | — | unverified |
| B2-C6 | Data contract, authored change: an edit takes effect when its revision is opened, and authored edits and timed run events are kept distinct in storage and in the UI. | L1 + L2 | TBD | — | unverified |
| B2-1a | Step 1: the route's authored length is 80,000 m (plan: polyline length equals the analytic length within the recorded tolerance). | L1 | TBD | — | unverified |
| B2-1b | Step 1: distance along the road is marked on the route. | L2 | TBD | — | unverified |
| B2-1c | Step 1: the demo has rolling terrain, a valley, a built-up section and named inspection stops. | L1 | TBD | — | unverified |
| B2-1d | Step 1: chainage on the curved analytical fixture of known length matches the known value within the recorded tolerance. | L1 | TBD | — | unverified |
| B2-1e | Step 1: the coordinate precision (plan: 1 mm) and the route-length tolerance are recorded. | L1 (record) | TBD | — | unverified |
| B2-1f | Step 1 (plan): the route is divided into 1 km segments with stable IDs. | L1 | TBD | — | unverified |
| B2-1g | Step 1 (plan): chainage is planimetric — raising terrain under the route changes no distance. | L1 | TBD | — | unverified |
| B2-2a | Step 2: the commands add, move and remove an object work at domain level, without the UI. | L1 | TBD | — | unverified |
| B2-2b | Step 2: the command change status works at domain level. | L1 | TBD | — | unverified |
| B2-2c | Step 2: the commands close and reopen a segment work at domain level. | L1 | TBD | — | unverified |
| B2-2d | Step 2: the commands raise and lower a bounded terrain patch work at domain level. | L1 | TBD | — | unverified |
| B2-2e | Step 2: commands apply as transactions to a draft, with undo and redo — undo then redo gives the identical canonical state. | L1 | TBD | — | unverified |
| B2-2f | Step 2: stable IDs survive tile changes — an entity has the same ID after its tile unloads and reloads. | L1 | TBD | — | unverified |
| B2-2g | Step 2: invalid geometry is rejected with an error beside the offending field. | L1 + L2 | TBD | — | unverified |
| B2-2h | Step 2: a nonfinite height is rejected with an error beside the offending field. | L1 + L2 | TBD | — | unverified |
| B2-2i | Step 2: a missing object reference is rejected with an error beside the offending field. | L1 + L2 | TBD | — | unverified |
| B2-3a | Step 3: a fallen tower switches to a toppled mesh and an obstacle footprint. | L1 + L3 | TBD | — | unverified |
| B2-3b | Step 3: a removed house can no longer be selected (its physical geometry: A2-2e). | L2 + L3 | TBD | — | unverified |
| B2-3c | Step 3: debris is a separate object the user can add and clear. | L1 + L2 | TBD | — | unverified |
| B2-3d | Step 3: a road closure changes the segment's status. | L1 + L2 | TBD | — | unverified |
| B2-3e | Step 3: a hill edit updates the shaded relief and the local 3D terrain. | L2 + L3 | TBD | — | unverified |
| B2-3f | Step 3: a road is closed only by an explicit segment closure — an object that visually overlaps the road leaves the segment open. | L1 | TBD | — | unverified |
| B2-4a | Step 4: the route overview and the object index stay in memory — an object whose chunk is not loaded is still found in the object list. | L1 + L2 | TBD | — | unverified |
| B2-4b | Step 4: after a brush edit, only the affected chunks and adjacent edges are invalidated. | L1 | TBD | — | unverified |
| B2-4c | Step 4: a selected entity keeps its ID when its mesh unloads. | L1 + L2 | TBD | — | unverified |
| B2-5a | Step 5: Compare with parent shows added, changed and removed entries with IDs, and route distance when applicable. | L1 + L2 | TBD | — | unverified |
| B2-5b | Step 5: a save writes a temporary file, validates it, then atomically replaces the working copy; a failed validation leaves the working copy unchanged. | L1 | TBD | — | unverified |
| B2-5c | Step 5: on conflicting parent versions both drafts are preserved and "Save as branch" is offered. | L1 + L2 | TBD | — | unverified |
| B2-5d | Step 5: dirty edits are recoverable after an interrupted save. | L1 + L2 | TBD | — | unverified |
| B2-6a | Step 6: the editor provides a layer list. | L2 | TBD | — | unverified |
| B2-6b | Step 6: the editor provides a searchable object list — a query narrows the list to matching objects. | L2 | TBD | — | unverified |
| B2-6c | Step 6: the editor provides a status inspector for the selected object. | L2 | TBD | — | unverified |
| B2-6d | Step 6: the editor shows a map scale. | L2 | TBD | — | unverified |
| B2-6e | Step 6: the editor shows units with displayed quantities. | L2 | TBD | — | unverified |
| B2-6f | Step 6: the editor shows an undo history. | L2 | TBD | — | unverified |
| B2-6g | Step 6: the editor shows a short change summary before saving. | L2 | TBD | — | unverified |
| B2-6h | Step 6: the same editing actions work through the normal UI and through domain tests, giving the same canonical state. | L1 + L2 | TBD | — | unverified |

Brief 02 statements covered by other rows and not repeated here:

- Build outcome (edit, save a revision, reopen exactly, baseline still opens) → A2-5a, A2-6a–A2-6h.
- Data contract, "undo restores the original samples" → A2-3c.
- Step 1, "fit entire route" and "jump to distance" controls → A2-1a, A2-1b.
- Step 3, removed house's physical geometry → A2-2e.
- Step 4, bounded neighbourhood around the camera → A2-1d. Shared edge samples → A2-3a, A2-3b.
- Step 5, Save as revision, Open revision → A2-6g, A2-6h. Undo and Redo → A2-2b, A2-2c, B2-2e.
- Step 5, interrupted save keeps the committed revision → A2-4a, A2-4b.

---

## 6. A3 — Brief 03 acceptance: vehicle profiles and repeatable runs

The five fixtures ("Given" column of the brief):

- **F1** — first observation at tick 0, then every 5 ticks; service unavailable on [10, 25); buffer size 2.
- **F2** — stationary test equipment draws a constant 60 W for 120 simulated seconds with sufficient charge.
- **F3** — same profile and seed on "Baseline" and "After storm"; the rover's route crosses the closed segment.
- **F4** — duplicate the aerial profile, select pause-on-outage, assign it and run (plan: service unavailable on [10, 25)).
- **F5** — repeat an identical run through UI and CLI at different playback speeds on the same pinned build.

### 6.1 Acceptance fixtures

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| A3-1a | F1: the captures at ticks 10 and 15 are queued. | L1 | TBD | — | unverified |
| A3-1b | F1: the capture at tick 20 overflows. | L1 | TBD | — | unverified |
| A3-1c | F1: the queued entries are delivered once, in capture order, at tick 25. | L1 | TBD | — | unverified |
| A3-1d | F1: the flush at tick 25 precedes the new tick-25 capture in the event log. | L1 | TBD | — | unverified |
| A3-1e | F1 (plan): the totals are captured 6, delivered 5, delayed 2, overflow 1, undelivered 0. | L1 | TBD | — | unverified |
| A3-2a | F2: consumption is 2 Wh within the declared numeric tolerance (plan: 120 intervals give exactly 2 Wh; the declared tolerance is zero). | L1 | TBD | — | unverified |
| A3-2b | F2: energy never becomes negative at any tick. | L1 | TBD | — | unverified |
| A3-3a | F3: on "Baseline" the rover proceeds. | L1 | TBD | — | unverified |
| A3-3b | F3: on "After storm" the rover stops at the closure (plan: at the entry of the closed segment in travel direction). | L1 | TBD | — | unverified |
| A3-3c | F3: the "After storm" run records the closed segment's ID (plan: in a blocked-reason event at the first clamped tick). | L1 | TBD | — | unverified |
| A3-4a | F4: the user sees a new version in the registry. | L2 | TBD | — | unverified |
| A3-4b | F4: movement pauses during the interval (plan: the positions at ticks 9…24 are equal). | L1 | TBD | — | unverified |
| A3-4c | F4: movement resumes on restoration (plan: tick 25 is the first tick to move). | L1 | TBD | — | unverified |
| A3-4d | F4: original runs retain their original profile. | L1 | TBD | — | unverified |
| A3-5a | F5: canonical domain events agree, including order (plan: identical canonical digests for the same manifest). | L1 + L2 | TBD | — | unverified |
| A3-5b | F5: screenshots, wall-clock timestamps and camera state are excluded from the comparison — changing them between the two runs leaves the result equal. | L1 + L2 | TBD | — | unverified |

### 6.2 Pass to Stage 4 (handoff items)

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| A3-6a | Runnable paired scenarios: the "Baseline" and "After storm" runs are committed as run plans and both run to completion. | L1 | TBD | — | unverified |
| A3-6b | Two sample profile behaviours are shipped and run. | L1 | TBD | — | unverified |
| A3-6c | An author-created variant exists, made through the UI. | L2 | TBD | — | unverified |
| A3-6d | An offline run bundle exists and opens with no network (plan: the run directory is bundle v1). | L1 + L4 | TBD | — | unverified |
| A3-6e | A golden event trace with expected counts is committed, and the engine reproduces it. | L1 | TBD | — | unverified |
| A3-6f | Physics variability is reported separately from deterministic authored events (plan: a tolerance test on worker ray heights, Windows against container). | L1 (record) | TBD | — | unverified |

---

## 7. B3 — Brief 03 build steps not covered by an A3 row

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| B3-0a | Build outcome: the results show which inspections finished. | L2 | TBD | — | unverified |
| B3-0b | Build outcome: the results show when a vehicle paused. | L2 | TBD | — | unverified |
| B3-0c | Build outcome: the results show what information reached the dashboard. | L2 | TBD | — | unverified |
| B3-P1 | Profile: the registry ships the aerial camera inspector `ridge-camera-v1` with the brief's fixture values (schema version 1, `aerial_waypoints`, cruise 8 m/s, battery 120 Wh, active draw 160 W, idle draw 40 W, `buffer_observations`, observation period 5 ticks, buffer limit 20, provenance "fictional exercise values"). | L1 | TBD | — | unverified |
| B3-P2 | Profile: the registry ships a wheeled maintenance rover profile. | L1 | TBD | — | unverified |
| B3-P3 | Profile: the registry is versioned and declarative — a variant with a different speed, battery or supported offline behaviour runs after adding only a new profile. | L1 | TBD | — | unverified |
| B3-P4 | Profile: the profile editor shows that a genuinely new behaviour requires an engine implementation. | L2 | TBD | — | unverified |
| B3-P5 | Profile: validation requires finite positive speed, usable capacity, draw and observation period; each violation is reported on its field. | L1 | TBD | — | unverified |
| B3-P6 | Profile: validation requires a nonnegative bounded integer buffer size. | L1 | TBD | — | unverified |
| B3-P7 | Profile: validation rejects unsupported motion IDs and behaviour IDs. | L1 | TBD | — | unverified |
| B3-P8 | Profile: a source with unknown characteristics is stored as a draft labelled "unknown". | L1 + L2 | TBD | — | unverified |
| B3-P9 | Profile: drafts stay editable. | L2 | TBD | — | unverified |
| B3-P10 | Profile: an attempt to run a draft returns field-level validation errors, and no run starts. | L1 + L2 | TBD | — | unverified |
| B3-1a | Step 1: the run manifest resolves the exercise revision, route or waypoint list, profile content hashes, weather preset, ordered event list, seed, model version and tick duration (plan: default 1000 ms, stored in every manifest). | L1 | TBD | — | unverified |
| B3-1b | Step 1: editing a profile later creates a new version; the earlier version is unchanged. | L1 | TBD | — | unverified |
| B3-1c | Step 1: an old run still resolves every one of its original inputs after profiles and scenario have been edited. | L1 | TBD | — | unverified |
| B3-2a | Step 2: the headless engine implements reset, advance-one-tick, pause, resume and finish. | L1 | TBD | — | unverified |
| B3-2b | Step 2: simulation time has one owner — the tick the UI shows always equals the tick of the engine's latest snapshot. | L2 | TBD | — | unverified |
| B3-2c | Step 2: at each tick the order is apply scheduled external changes, update motion and energy, record observations, emit state (plan: reset yields tick 0 with no motion and no energy). | L1 | TBD | — | unverified |
| B3-2d | Step 2: object ID and event ID are the tie-breakers within each phase — the result does not depend on input order. | L1 | TBD | — | unverified |
| B3-2e | Step 2: external event intervals are start-inclusive and end-exclusive. | L1 | TBD | — | unverified |
| B3-3a | Step 3: ground movement follows the authored road. | L1 | TBD | — | unverified |
| B3-3b | Step 3: the aerial inspector follows its fixed inspection waypoints (plan: at absolute heights). | L1 | TBD | — | unverified |
| B3-3c | Step 3: the run's visual scene uses Stage 1's height field. | L3 | TBD | — | unverified |
| B3-3d | Step 3: task completion is recorded by stop ID. | L1 | TBD | — | unverified |
| B3-4a | Step 4: a user can schedule the telemetry service as unavailable over an interval. | L2 | TBD | — | unverified |
| B3-4b | Step 4: observation time and delivery time are shown separately. | L2 | TBD | — | unverified |
| B3-4c | Step 4 (plan): each observation record carries its ID, vehicle, capture tick, position, target ID, battery and fate. | L1 | TBD | — | unverified |
| B3-5a | Step 5: the idle draw applies while a vehicle waits. | L1 | TBD | — | unverified |
| B3-5b | Step 5: at exhaustion motion stops and the first exhausted tick is logged (plan: energy clamps at zero, the event is emitted once, capture also stops). | L1 | TBD | — | unverified |
| B3-5c | Step 5: the weather preset has a documented, fictional effect (plan: rain lengthens inspection dwell). | L1 | TBD | — | unverified |
| B3-5d | Step 5: the log records which assumption caused a delay. | L1 | TBD | — | unverified |
| B3-6a | Step 6: Duplicate profile works in the UI. | L2 | TBD | — | unverified |
| B3-6b | Step 6: Validate works in the UI. | L2 | TBD | — | unverified |
| B3-6c | Step 6: Save version works in the UI. | L2 | TBD | — | unverified |
| B3-6d | Step 6: Assign to vehicle works in the UI. | L2 | TBD | — | unverified |
| B3-6e | Step 6: Schedule event works in the UI. | L2 | TBD | — | unverified |
| B3-6f | Step 6: unsupported properties are shown directly (plan: shown, not dropped). | L1 + L2 | TBD | — | unverified |
| B3-6g | Step 6: every event-log entry has tick, kind, entity, reason and sequence number. | L1 | TBD | — | unverified |
| B3-6h | Step 6: the replay scrubber reads recorded state — at tick N it shows exactly the state recorded for tick N. | L1 + L2 | TBD | — | unverified |

Brief 03 statements covered by other rows and not repeated here:

- Build outcome, "adds a new inspection vehicle through a form, runs it, schedules a service outage and replays" → U-3a–U-3f.
- Prerequisite scope sentence (no radio propagation, countermeasure performance or military aircraft behaviour) → U-5c, X-25.
- Step 1, "an old run must still resolve its original inputs" for the profile → A3-4d.
- Step 3, rover stops at a closed segment's entry and records a blocked reason → A3-3b, A3-3c.
- Step 3, route progression tied to simulation time at every render speed → A3-5a, X-10.
- Step 4, buffering inspector → A3-1a–A3-1e. Pause-on-outage inspector → A3-4b, A3-4c.
- Step 5, Wh integrated from watts and elapsed simulation hours → A3-2a.

---

## 8. A4 — Brief 04 acceptance: comparison, product testing and release

### 8.1 Verification matrix

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| A4-1a | Unit: coordinate conversion — known expected values pass. | L1 | TBD | — | unverified |
| A4-1b | Unit: route chainage — known expected values pass. | L1 | TBD | — | unverified |
| A4-1c | Unit: height boundaries — known expected values pass. | L1 | TBD | — | unverified |
| A4-1d | Unit: Wh arithmetic — known expected values pass. | L1 | TBD | — | unverified |
| A4-1e | Unit: event order — known expected values pass. | L1 | TBD | — | unverified |
| A4-1f | Unit: observation counters — known expected values pass. | L1 | TBD | — | unverified |
| A4-1g | Unit: the fixtures of A4-1a–f include empty inputs and exhausted inputs, each with a known expected value that passes. | L1 | TBD | — | unverified |
| A4-2a | Persistence: the undo/redo fixture reopens with its expected state. | L1 + L2 | TBD | — | unverified |
| A4-2b | Persistence: the interrupted-save fixture reopens, and the operator is shown the result. | L1 + L2 | TBD | — | unverified |
| A4-2c | Persistence: the legacy fixture migrates, and the operator is shown the result (plan: one real v1→v2 migration with a notice). | L1 + L2 | TBD | — | unverified |
| A4-2d | Persistence: an unknown future schema produces an actionable error. | L1 + L2 | TBD | — | unverified |
| A4-2e | Persistence: the unknown-format file retains its original bytes (hash equal before and after). | L1 | TBD | — | unverified |
| A4-3a | Integration: same-build UI and CLI runs with the same immutable inputs, containing a service restoration and a blocked road, give matching canonical domain-event digests. | L1 + L2 | TBD | — | unverified |
| A4-3b | Integration: numeric physics differences between supported builds, if present, are within explicit tolerances that a test asserts. | L1 + L4 | TBD | — | unverified |
| A4-4a | Paired experiment: comparing identical revisions, all deltas are zero. | L1 + L2 | TBD | — | unverified |
| A4-4b | Paired experiment: comparing "Baseline" with "After storm", the unfinished rover inspection traces to the closure event. | L1 + L2 | TBD | — | unverified |
| A4-5a | End to end: on a fresh local user profile, every step succeeds through the product UI — open the atlas, enter Ridge Road, edit a tower and a road, create a new profile, run, compare, export, reopen. | L2 + L3 | TBD | — | unverified |
| A4-5b | End to end: failures from that run are collected with exact reproduction steps. | L1 (record) | TBD | — | unverified |
| A4-6a | Offline and recovery: with the network disabled, the bundle imports into a fresh installation and the original bundle replays offline. | L3 + L4 + M (C1, C3) | TBD | — | unverified |
| A4-6b | Offline and recovery: a copy with one corrupted asset identifies the failed asset. | L1 + L2 | TBD | — | unverified |
| A4-6c | Offline and recovery: the damaged copy loads no partial run. | L1 + L2 | TBD | — | unverified |
| A4-7a | Performance: on the demo laptop, cached startup, 2D/3D view switch, peak memory and repeated jumps to 0/40/80 km are measured, and the record holds build, OS, CPU, RAM, fixture and the actual timings (plan: `perf.json`). | L3 | TBD | — | unverified |
| A4-7b | Performance: cached startup is ≤ 30 s. | L3 | TBD | — | unverified |
| A4-7c | Performance: the 2D/3D view switch is ≤ 1 s. | L3 | TBD | — | unverified |
| A4-7d | Performance: the record shows pass/fail against both targets and any fallback. | L3 | TBD | — | unverified |

### 8.2 Deliver the comparison workflow

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| A4-8a | Paired runs: a user picks two scenario revisions and one common profile version, schedule, seed and run duration. | L2 | TBD | — | unverified |
| A4-8b | Paired runs: common inputs are locked by default. | L2 | TBD | — | unverified |
| A4-8c | Paired runs: every changed input is displayed, including map and model versions. | L1 + L2 | TBD | — | unverified |
| A4-8d | Paired runs: unmatched runs can be viewed side by side with a clear list of differences. | L2 | TBD | — | unverified |
| A4-8e | Paired runs: the UI and the export use the same metrics implementation — the values on screen equal the values in the exported metrics CSV. | L1 + L2 | TBD | — | unverified |
| A4-9 | Metrics: the comparison reports completed inspections, battery use, unavailable-service time, delayed observations, undelivered count and overflow count, computed as defined in B4-2a–B4-2f. | L1 + L2 | TBD | — | unverified |
| A4-10a | Inspectable results: clicking a metric filters the event list. | L2 | TBD | — | unverified |
| A4-10b | Inspectable results: clicking a metric moves the replay cursor to the relevant tick. | L2 | TBD | — | unverified |
| A4-10c | Inspectable results: the scenario revision and the profile version are shown beside the timeline. | L2 | TBD | — | unverified |
| A4-10d | Inspectable results: comparing baseline and storm runs shows the road segment and the first blocked tick that account for an unfinished stop. | L1 + L2 | TBD | — | unverified |
| A4-10e | Inspectable results: a cause is claimed only when a matching reason event exists; without one, no cause is shown. | L1 + L2 | TBD | — | unverified |
| A4-11a | Run bundle: export writes a portable run bundle (contents: B4-4a–B4-4c). | L1 + L2 | TBD | — | unverified |
| A4-11b | Run bundle: import into a fresh offline profile validates hashes and schema compatibility. | L1 + L4 | TBD | — | unverified |
| A4-11c | Run bundle: after import, replay is displayed from the recorded state. | L1 + L2 | TBD | — | unverified |
| A4-11d | Run bundle: "reproduced" appears only after a successful rerun under compatible conditions (plan: only `bundle rerun` may say it); an imported replay is never labelled reproduced. | L1 + L2 | TBD | — | unverified |
| A4-12a | Release package: a native launch path exists for every OS actually tested. | L3 + M (C3) | TBD | — | unverified |
| A4-12b | Release package: a headless container path exists — the image builds and runs. | L4 | TBD | — | unverified |
| A4-12c | Release package: the documentation separates initial install requirements from offline use. | L1 (record) | TBD | — | unverified |
| A4-12d | Release package: the sample exercise opens from the start screen. | L2 + L3 | TBD | — | unverified |
| A4-12e | Release package: install instructions, a three-minute walkthrough and a known-limits sheet are published with the build. | L1 (record) | TBD | — | unverified |

### 8.3 Three-minute product demonstration

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| A4-13a | 0:00–0:30 (open the regional atlas, inspect the relief source, enter Ridge Road): the map identifies its source and date. | L2 + L3 | TBD | — | unverified |
| A4-13b | 0:00–0:30: the exercise identifies its fictional location. | L2 + L3 | TBD | — | unverified |
| A4-14a | 0:30–1:15 (topple the tower, close the Valley Yard segment, save a revision, toggle views): both views agree on the edited object. | L2 + L3 | TBD | — | unverified |
| A4-14b | 0:30–1:15: the change list names the segment. | L2 | TBD | — | unverified |
| A4-15 | 1:15–2:05 (duplicate an inspection vehicle profile, choose its outage behaviour, run the scheduled event): the time scrubber shows when observations were captured, delivered or lost. | L2 + L3 | TBD | — | unverified |
| A4-16a | 2:05–3:00 (compare the revised run to a matched baseline, reopen an exported bundle): a metric difference can be traced to an event. | L2 + L3 | TBD | — | unverified |
| A4-16b | 2:05–3:00: the saved run can be inspected independently from the reopened bundle. | L2 + L3 | TBD | — | unverified |
| A4-17 | The four demonstration segments, performed in order, complete within three minutes (plan: scripted walkthrough asserted ≤ 180 s). | L3 | TBD | — | unverified |

### 8.4 Release decision and handoff

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| A4-18 | The complete matrix (A4-1a … A4-7d) is run against a tagged candidate (plan: on a build made from the tag). | L1 (record) | TBD | — | unverified |
| A4-19a | The release notes record the actual commands. | L1 (record) | TBD | — | unverified |
| A4-19b | The release notes record the results. | L1 (record) | TBD | — | unverified |
| A4-19c | The release notes record the supported hosts. | L1 (record) | TBD | — | unverified |
| A4-19d | The release notes record the outstanding failures. | L1 (record) | TBD | — | unverified |
| A4-19e | The release notes record the package hashes. | L1 (record) | TBD | — | unverified |
| A4-20a | Release blocker — data loss: the blocker checklist in the release notes shows no open case (supporting rows: A2-4a, A2-4b, A4-2a–A4-2e, B2-5d). | L1 (record) | TBD | — | unverified |
| A4-20b | Release blocker — an unopenable bundled exercise: no open case (supporting rows: A1-1b, A4-12d). | L1 (record) | TBD | — | unverified |
| A4-20c | Release blocker — contradictory metrics: no open case (supporting rows: A4-4a, A4-8e). | L1 (record) | TBD | — | unverified |
| A4-20d | Release blocker — missing offline assets: no open case (supporting rows: A1-1a, A1-1b, A1-5a, A4-6a). | L1 (record) | TBD | — | unverified |
| A4-20e | Release blocker — an incorrect saved replay: no open case (supporting rows: A4-11c, B3-6h). | L1 (record) | TBD | — | unverified |
| A4-21 | The release notes distinguish tests run on physical laptops from CI-only checks. | L1 (record) | TBD | — | unverified |
| A4-22 | An available 2D fallback is shown beside every unverified 3D platform. | L1 (record) | TBD | — | unverified |

---

## 9. B4 — Brief 04 build steps not covered by an A4 row

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| B4-0a | Build outcome: a second person installs GOR on a laptop and, while offline, edits a scenario, adds a fictional inspection vehicle, compares two runs and reopens the exact evidence behind the comparison. | M (C3) | TBD | — | unverified |
| B4-2a | Metric definition: completed inspections = completed / assigned unique stop IDs (plan: assigned = the stop IDs in the run plan). | L1 | TBD | — | unverified |
| B4-2b | Metric definition: battery use = starting minus ending Wh, per vehicle. | L1 | TBD | — | unverified |
| B4-2c | Metric definition: unavailable-service time = the union of clipped outage intervals. | L1 | TBD | — | unverified |
| B4-2d | Metric definition: delayed observations = delivered observations with delivery tick greater than capture tick. | L1 | TBD | — | unverified |
| B4-2e | Metric definition: undelivered and overflow counts are shown separately. | L1 + L2 | TBD | — | unverified |
| B4-2f | Metric definition, zero denominator: with no assigned inspections the counts are zero and the value shown is the explicit "no assigned inspections". | L1 + L2 | TBD | — | unverified |
| B4-4a | Bundle contents: the versioned scenario and profile snapshots, and the required exercise assets or their bundled content-addressed copies. | L1 | TBD | — | unverified |
| B4-4b | Bundle contents: manifest, event log, metrics CSV, assumptions, source attribution and checksums. | L1 | TBD | — | unverified |
| B4-4c | Bundle contents: a format version, units, step duration and engine build ID. | L1 | TBD | — | unverified |
| B4-4d | Bundle contents (plan): a comparison bundle holds both runs, the comparison manifest and the recorded states. | L1 | TBD | — | unverified |
| B4-4e | Bundle contents (plan): a self-contained `report.html` that references no external resource. | L1 | TBD | — | unverified |
| B4-4f | Bundle import (plan): every hash and schema is validated before anything is loaded, and a path-traversal entry is rejected. | L1 | TBD | — | unverified |
| B4-5a | Release package (plan): the Windows package contains the exes, `mujoco.dll`, the app-local VC++ runtime, assets and docs. | L1 (record) | TBD | — | unverified |
| B4-5b | Release package (plan): a `dumpbin /dependents` audit of the packaged binaries finds every non-system DLL inside the package. | L1 (record) | TBD | — | unverified |

Brief 04 statements covered by other rows and not repeated here:

- Workflow item 1 (paired runs) → A4-8a–A4-8e. Item 3 (inspectable results) → A4-10a–A4-10e.
- Workflow item 4, import, replay and the word "reproduced" → A4-11b–A4-11d.
- Workflow item 5, "build and test scripts must return nonzero on failure" → X-27, X-28, X-29.
- Workflow item 5, walkthrough within three minutes → A4-17.
- Closing paragraph, scope ends at civilian inspection and outage experiments → U-5, X-25, X-26.

---

## 10. U — Project owner's binding requirements

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| U-1 | S1 · Milestone 1 shows an aerial inspection drone moving in 3D: in the native 3D view the drone's position changes as ticks advance. | L3 | TBD | — | unverified |
| U-2a | S1 · First runnable milestone: the app launches offline and the atlas opens (same condition as A1-1a). | L3 + M (C1) | TBD | — | unverified |
| U-2b | S1 · From the atlas, the user enters Ridge Road. | L2 + L3 | TBD | — | unverified |
| U-2c | S1 · The user selects a drone, and the selection is shown. | L2 + L3 | TBD | — | unverified |
| U-2d | S1 · Pause stops the drone: its tick and position stop changing. | L2 + L3 | TBD | — | unverified |
| U-2e | S1 · "Advance one tick" raises the tick by exactly one. | L2 + L3 | TBD | — | unverified |
| U-2f | S1 · After that step the drone's position is the same in the 2D view, in the 3D view and in the headless runner (plan: integer, exercise-wide; 3D value read back from MuJoCo by the worker; `gor-headless state --tick N`). | L1 + L2 + L3 | TBD | — | unverified |
| U-2g | S1 · The flow U-2a–U-2f is built end to end before any editor work: the `stage-1` tag precedes the first editor commit. | L1 (record) | TBD | — | unverified |
| U-3a | S3 · A user creates a drone profile through the UI. | L2 | TBD | — | unverified |
| U-3b | S3 · The user sets the profile's speed through the UI, and the saved profile holds that value. | L2 | TBD | — | unverified |
| U-3c | S3 · The user sets the profile's battery capacity through the UI, and the saved profile holds that value. | L2 | TBD | — | unverified |
| U-3d | S3 · The user assigns waypoints through the UI, and the run uses them. | L2 | TBD | — | unverified |
| U-3e | S3 · The user chooses how the drone behaves during a telemetry outage through the UI, and the run uses that behaviour. | L2 | TBD | — | unverified |
| U-3f | S3 · The user replays what happened: the replay shows the recorded run of that drone. | L2 + L3 | TBD | — | unverified |
| U-4a | S4 · Final demonstration: after the user closes a road and schedules a telemetry outage, the product shows why the rover missed an inspection (plan: the blocked segment and the first blocked tick). | L1 + L2 + L3 | TBD | — | unverified |
| U-4b | S4 · It shows what the drone recorded while disconnected (plan: its queued and overflowed observations). | L1 + L2 + L3 | TBD | — | unverified |
| U-4c | S4 · It shows when those observations reached the dashboard (plan: each observation's capture tick and delivery tick). | L1 + L2 + L3 | TBD | — | unverified |
| U-4d | S4 · The exported run lets another person inspect that evidence offline: after import into a fresh profile with no network, U-4a–U-4c are read from the imported bundle (plan: test `final_demo_question` and `report.html`). | L1 + L2 + L4 | TBD | — | unverified |
| U-5a | S1+ · Scope: every vehicle profile in the product is fictional. | L1 | TBD | — | unverified |
| U-5b | S3 · Scope: outages are scheduled intervals only — the only way an outage arises is an interval a user scheduled. | L1 + L2 | TBD | — | unverified |
| U-5c | S1+ · Scope: real-world jammer placement, military threat modelling, RF propagation and barrier-breach simulation do not appear in the product — no screen, control, field, profile or command (scan: X-25). | L1 + L2 | TBD | — | unverified |
| U-6a | S1+ · Reporting: each stage report gives the exact launch commands. | L1 (record) | TBD | — | unverified |
| U-6b | S1+ · Reporting: each stage report gives the exact test commands. | L1 (record) | TBD | — | unverified |
| U-6c | S1+ · Reporting: each stage report states what passed. | L1 (record) | TBD | — | unverified |
| U-6d | S1+ · Reporting: each stage report states what failed. | L1 (record) | TBD | — | unverified |
| U-6e | S1+ · Reporting: each stage report states which platforms were actually verified. | L1 (record) | TBD | — | unverified |
| U-6f | S1+ · Reporting: a native 3D viewer that could not be tested is reported as `unverified`. | L1 (record) | TBD | — | unverified |

---

## 11. R — Realism track (extension beyond the briefs)

**These rows are not in any brief.** They come from the plan's "Realism track" and the owner's decision that the map location be adjustable, bird's-eye, with 3D terrain and buildings from open data. They never replace a brief row.

- **Gating:** each group starts only after the brief stage it builds on has passed its acceptance rows — never before.
- **Pack type:** a real-terrain pack is tied to a geographic site and is a different, labelled pack type. Ridge Road keeps no geographic transform (B1-3f).
- **Checks are tolerance-based** and are reported separately from the briefs' exact Ridge Road gates.

### 11.1 R1 — navigable atlas (with Stage 1)

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| R-1a | The atlas can be panned across the whole cached extent (lon 13°E–45°E, lat 43°N–57°N). | L2 | TBD | — | unverified |
| R-1b | The atlas can be zoomed. | L2 | TBD | — | unverified |
| R-1c | "Go to coordinate" centres the atlas on the entered coordinate. | L2 | TBD | — | unverified |

### 11.2 R2 — real-terrain pack (after the Stage 2 gate)

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| R-2a | "Select area" in the atlas defines the box for a real-terrain pack. | L2 | TBD | — | unverified |
| R-2b | The separate, explicitly run prep tool `tools/area-prep` downloads the Copernicus GLO-30 tile(s) and an OpenStreetMap extract for that box and writes a real-terrain exercise pack. | L1 (record) | TBD | — | unverified |
| R-2c | The pack holds measured relief on the standard chunk grid (same `ChunkSpec` and integer samples as Ridge Road). | L1 | TBD | — | unverified |
| R-2d | OpenStreetMap building footprints appear extruded in the 3D view. | L1 + L3 | TBD | — | unverified |
| R-2e | Real road centrelines, when included, load as routes. | L1 | TBD | — | unverified |
| R-2f | The pack records source, version, retrieval date and hashes. | L1 | TBD | — | unverified |
| R-2g | The pack opens offline like any other exercise. | L2 + L4 | TBD | — | unverified |
| R-2h | One sample area in Ukraine is committed and opens from a clean checkout. | L1 + L2 | TBD | — | unverified |
| R-2i | The pack is editable with the same edit commands as Ridge Road. | L1 + L2 | TBD | — | unverified |
| R-2j | `ATTRIBUTION.md` carries "© OpenStreetMap contributors" and the ODbL share-alike note. | L1 (record) | TBD | — | unverified |

### 11.3 R3 — runs and bundles on real-terrain packs (with Stages 3–4)

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| R-3a | Profiles, outages and runs work unchanged on the real-terrain sample pack: a run completes on the same engine. | L1 | TBD | — | unverified |
| R-3b | Comparison works unchanged on runs from the real-terrain pack. | L1 + L2 | TBD | — | unverified |
| R-3c | Bundles from such runs export and import, and carry the data attributions. | L1 | TBD | — | unverified |

### 11.4 Labelling and tolerance checks (with R2)

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| R-4a | A real-terrain pack is a distinct pack type and is labelled in the UI as tied to a geographic site. | L1 + L2 | TBD | — | unverified |
| R-4b | With the realism track present, Ridge Road still has no geographic transform (B1-3f still passes). | L1 | TBD | — | unverified |
| R-5a | Route length on the real-terrain pack agrees with the geodesic length within the stated tolerance. | L1 | TBD | — | unverified |
| R-5b | Heights on the real-terrain pack agree with the source samples within the stated tolerance. | L1 | TBD | — | unverified |
| R-5c | These tolerance results are reported separately from the exact Ridge Road gates. | L1 (record) | TBD | — | unverified |

---

## 12. X — Cross-cutting rules from the plan

### 12.1 Determinism

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| X-1 | S1 · The canonical JSON writer sorts keys itself: the same value built in a different key order serialises to identical bytes. | L1 | TBD | — | unverified |
| X-2 | S1 · The canonical JSON writer rejects floats. | L1 | TBD | — | unverified |
| X-3 | S1 · Canonical state is integer-only (ticks, progress in µm, energy in µJ): no canonical snapshot, event or manifest value is a float. | L1 | TBD | — | unverified |
| X-4 | S1 · Every directory walk is sorted: a pack's content hash is the same whatever order its files were created in. | L1 | TBD | — | unverified |
| X-5 | S1 · Manifest paths use `/` on every platform. | L1 | TBD | — | unverified |
| X-6 | S1 · The canonical event digest is SHA-256 over canonical event lines and excludes wall-clock timestamps, build ID, camera and screenshots. | L1 | TBD | — | unverified |
| X-7 | S1 · Line endings cannot change hashes: assets and fixtures are marked `-text` in `.gitattributes`, and committed pack hashes verify on a Windows checkout and in the Linux container. | L1 + L4 | TBD | — | unverified |
| X-8 | S1 · The same inputs give the same canonical result from `gor-headless` on Windows and in the container ("UI = CLI = container"). | L1 + L4 | TBD | — | unverified |
| X-9 | S3 · Runs execute only from a compiled manifest file, and the CLI is fed the same file the UI produced. | L1 + L2 | TBD | — | unverified |
| X-10 | S3 · Every tick is recorded regardless of playback speed. | L1 + L2 | TBD | — | unverified |
| X-11 | S1 · Playback pause is a UI state, never a domain event: pausing and resuming playback adds no event and leaves the digest unchanged. | L1 + L2 | TBD | — | unverified |
| X-12 | S1 · Release builds have `overflow-checks = true`. | L1 | TBD | — | unverified |
| X-13 | S3 · The seeded RNG (SplitMix64) gives the same sequence for the same seed. | L1 | TBD | — | unverified |
| X-14 | S1+ · The Ridge Road generator is deterministic: two runs give byte-identical output. | L1 | TBD | — | unverified |

### 12.2 Dependency isolation

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| X-15 | S1+ · The `gor-headless` dependency tree contains no windowing crate (winit, eframe) and no MuJoCo crate. | L1 | TBD | — | unverified |
| X-16 | S1+ · The `gor.exe` and `gor-headless` dependency trees contain no network crate (dependency audit test). | L1 | TBD | — | unverified |
| X-17 | S1+ · `gor.exe` does not link MuJoCo: only `gor-physics` and `gor-view3d` depend on it. | L1 | TBD | — | unverified |
| X-18 | S1+ · No crate other than the window host `gor-app` depends on the UI crate `gor-ui`. | L1 | TBD | — | unverified |

### 12.3 3D worker isolation

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| X-19 | S1 · Each forced fault — `GOR_3D_FAULT` set to `missing-dll`, `abort`, `timeout`, `bad-gl` — shows "3D unavailable: *reason* — Retry" and leaves the app alive. | L3 | TBD | — | unverified |
| X-20 | S1 · `--no-3d` starts the app with 3D off and the 2D views working. | L3 | TBD | — | unverified |
| X-21 | S1 · A 3D failure after startup is handled the same way as one at startup: the message appears and the editor stays alive. | L3 | TBD | — | unverified |

### 12.4 Labelling

The label text is: "Indicative simulation — fictional profiles and authored outages — not validated for operational planning."

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| X-22 | S1+ · Every screen carries the label. | L2 | TBD | — | unverified |
| X-23 | S4 · Every report carries the label. | L1 | TBD | — | unverified |
| X-24 | S3 · Every bundle carries the label. | L1 | TBD | — | unverified |

### 12.5 Scope guard

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| X-25 | S1+ · No RF or jamming concept appears in product strings: a scan of UI text, CLI help, schema keys and shipped profiles finds no RF emission or propagation, jammer placement, military platform or threat modelling, or barrier-breach term. | L1 + L2 | TBD | — | unverified |
| X-26 | S4 · The product has no Steam distribution, multiplayer, telemetry-upload or reinforcement-learning feature. | L1 | TBD | — | unverified |

### 12.6 Scripts

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| X-27 | S1+ · `scripts\build.ps1` and its `.sh` twin exit non-zero when the build fails. | L1 + L4 | TBD | — | unverified |
| X-28 | S1+ · `scripts\test.ps1` and its `.sh` twin exit non-zero when a test fails. | L1 + L4 | TBD | — | unverified |
| X-29 | S1+ · `scripts\setup.ps1` exits non-zero on failure, including a fetched MuJoCo library that does not match its pinned SHA-256. | L1 | TBD | — | unverified |

### 12.7 Repository and process

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| X-30 | S1+ · The repository contains no `.github/` files. | L1 (record) | TBD | — | unverified |
| X-31 | S1+ · Every commit message ends with `Created by martin.matysek` and carries no Claude attribution. | L1 (record) | TBD | — | unverified |
| X-32 | S1+ · Each verified stage is committed, tagged `stage-N` and pushed to `origin/main`, with `docs/ACCEPTANCE.md` and `docs/STATUS.md` updated in that commit. | L1 (record) | TBD | — | unverified |
| X-33 | S1+ · Each stage had an independent review by a fresh agent given the brief's acceptance table and the code, and its findings were fixed before the stage commit. | L1 (record) | TBD | — | unverified |
| X-34 | S3 · `docs/TICK_SEMANTICS.md` exists, and the golden tests for fixtures 1, 2 and 4 assert its hand-derived values. | L1 | TBD | — | unverified |

---

## 13. Cannot be verified by the build agent

The build agent cannot perform these four checks. Each stays `unverified` until a person does the checklist step and records the date, host, build ID and result in `docs/STATUS.md`. The substitute in the third column is recorded under Achieved; it never makes a row `pass`.

| Step | What cannot be verified | What the agent does instead | Manual checklist step | Rows that require it |
| --- | --- | --- | --- | --- |
| C1 | Native launch with the laptop's networking physically off (the agent would cut itself off). | Dependency audit (X-16) and the `--network none` container (`L4`). | Turn on airplane mode and unplug any network cable. Start `gor.exe` from the installed demo. Confirm the atlas opens, then open Ridge Road. At Stage 4, also import the exported bundle into a fresh profile directory and replay it. | A1-1a, A1-1b, U-2a, A4-6a |
| C2 | A host that truly lacks OpenGL. | Forced faults on the demo laptop (X-19, X-20, X-21). | On a machine or VM with no working OpenGL driver, start `gor.exe`. Confirm the 3D panel shows "3D unavailable" with a reason. Confirm the atlas and the 2D exercise view respond. Run `gor-headless smoke` and confirm it exits 0. | A1-4a, A1-4b |
| C3 | A clean-OS fresh installation (Windows 11 Home has no Windows Sandbox). | A fresh profile directory and the package unpacked into a new directory; `dumpbin` audit (B4-5b). | On a Windows 11 machine that has never had GOR, Rust, MuJoCo or the VC++ runtime installed, follow only the install guide. Start the app and open the sample exercise from the start screen. Go offline (C1), import the bundle and replay it. For B4-0a a second person then edits a scenario, adds a vehicle, compares two runs and reopens the bundle. | A4-6a, A4-12a, B4-0a |
| C4 | Any OS other than the Windows 11 demo laptop natively. | Linux as the headless container only (`L4`), and only if Docker Desktop starts. | On the other OS, build from `README.md`, start the app, run the scripted self-test and inspect the captured frames. Record OS, hardware, command and result in the hosts table. | No row requires it. Until it is done, A1-4c, A4-19c, A4-22, U-6e and U-6f must show that OS as `unverified` for native 3D. |

Eight rows carry an `M` level and so cannot reach `pass` on agent evidence alone: A1-1a, A1-1b, A1-4a, A1-4b, A4-6a, A4-12a, B4-0a, U-2a.

---

## 14. Count summary

| Section | Rows | unverified | pass | fail |
| --- | --- | --- | --- | --- |
| A1 — brief 01 acceptance | 18 | 18 | 0 | 0 |
| B1 — brief 01 build steps | 41 | 41 | 0 | 0 |
| A2 — brief 02 acceptance | 32 | 32 | 0 | 0 |
| B2 — brief 02 build steps | 51 | 51 | 0 | 0 |
| A3 — brief 03 acceptance | 22 | 22 | 0 | 0 |
| B3 — brief 03 build steps | 40 | 40 | 0 | 0 |
| A4 — brief 04 acceptance | 66 | 66 | 0 | 0 |
| B4 — brief 04 build steps | 15 | 15 | 0 | 0 |
| U — owner requirements | 27 | 27 | 0 | 0 |
| R — realism track | 21 | 21 | 0 | 0 |
| X — cross-cutting plan rules | 34 | 34 | 0 | 0 |
| **Total** | **367** | **367** | **0** | **0** |
