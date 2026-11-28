# 02 · Editable corridor and scenario history

**Build outcome.** A user opens a fictional 80 km inspection road, marks a tower as fallen, removes a damaged building, adds debris, closes a road section and saves the result as a new scenario revision. Reopening that revision reconstructs exactly what was edited. A colleague can still open the baseline.

**Start from Stage 1.** Reuse its Rust world state, 2D editor, 3D viewer and synthetic exercise pack. Keep authoring in exercise-local metres. The regional atlas remains available as a reference screen. This is the planning surface for the civilian inspection exercise.

## Data contract

| Record | Minimum fields and meaning |
| --- | --- |
| Exercise base | Stable ID and content hash, schema version, synthetic elevation chunk manifest, route vertices, baseline entities. The installed base is immutable. |
| Entity | Stable ID, kind, local pose, shape or asset reference, status. First kinds are building, utility tower, depot, barrier and debris. Each kind declares its supported statuses. |
| Route | ID, ordered vertices and stable segment IDs. Derive cumulative distance along the polyline in metres. Save closures against stable segment IDs. |
| Revision | ID, parent revision, base hash, ordered edits with unique command IDs, scenario label and schema version. Preserve ordered edits even when two share a display timestamp. |
| Terrain edit | Bounded local area and a signed elevation delta in metres. Store the brush footprint and exact sample changes so undo restores the original samples. |
| Authored change | An edit takes effect when its revision is opened. Stage 3 introduces timed events inside a run. Preserve the distinction in storage and UI. |

## Build in this order

1. **Extend the demo.** Create one surveyed-in-game route with an 80,000 m authored length, marked distance along the road, rolling terrain, a valley, a built-up section and named inspection stops. Use an analytical fixture with known length so the implementation can verify chainage on a curved path. Add “fit entire route” and “jump to distance” controls. Record the coordinate precision and route-length tolerance.
2. **Implement commands before panels.** Add, move and remove objects, change status, close/reopen a segment and raise/lower a bounded terrain patch. Apply transactions to a draft with undo and redo. Stable IDs survive tile changes. Reject invalid geometry, nonfinite heights and missing object references with an error beside the offending field.
3. **Give edits visible consequences.** A fallen tower switches to a toppled mesh and obstacle footprint. Removing a house clears its selectable and physical geometry. Debris remains a separate object the user may add or clear. A road closure changes the segment's status. A hill edit updates shaded relief and the local 3D terrain. Define precisely when a road is closed using an explicit segment closure so visual overlap alone never silently closes it.
4. **Keep long routes interactive.** Hold the route overview and object index in memory. Load a bounded neighbourhood of terrain and collision geometry around the active camera. Share edge samples across chunks. Invalidate only affected chunks and adjacent edges after a brush edit. Keep a selected entity's ID when its mesh unloads.
5. **Persist revisions.** Implement Save as revision, Open revision, Compare with parent, Undo and Redo. Show added, changed and removed entries with IDs and route distance when applicable. Save to a temporary file, validate, then atomically replace the working copy. On conflicting parent versions, preserve both drafts and offer Save as branch. Keep dirty edits recoverable after an interrupted save.
6. **Make the editor usable.** Provide a layer list, searchable object list, status inspector, map scale, visible units, undo history and a short change summary before saving. The same actions should work through the normal UI and domain tests.

## Reference exercise

Open “Ridge Road / Baseline.” At the named Valley Yard stop, topple the tower, delete the vacant building, add one debris pile and close the adjoining road segment. Raise a patch that touches two terrain chunks. Save “After storm.” Reopen both revisions and toggle the changed objects in the comparison view.

## Acceptance and handoff

| Test | Observable pass condition |
| --- | --- |
| Whole-road navigation | Jump to 0, 40 and 80 km and return to the overview. Distances follow the route. The editor never loads the entire corridor into the local physics scene. |
| Edit consistency | Picking, rendering and collision queries identify the same surviving objects after changes, undo, redo and reload. The deleted house leaves no invisible collider. |
| Chunk seam | Elevation agrees at shared boundary samples before and after a brush edit. Undo restores the original terrain hash. |
| Save failure | Interrupt saving after the temporary write. On restart, the last committed revision still opens. The original baseline hash is unchanged. |
| Reproducible branch | Opening “After storm” reproduces the canonical edited state. Reapplying the same command ID does not duplicate debris. Unknown schema versions and missing bases identify the incompatible record. |

**Pass to Stage 3:** the two immutable demo revisions, a known route-length fixture, serialized edit examples and the editor's smoke-test command. A user should be able to author “After storm” entirely in the shipped UI.
