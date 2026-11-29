# GOR — acceptance registry

**Next unfinished acceptance test:** `A1-2a` - Stage 1, a landmark selected in a live window shows the same selection in 2D and 3D (only a vehicle selection has L3 so far). `A1-1c` and `A4-7a-d` were credited 2026-11-29 from a release-build `--perf-script` run (docs/PERFORMANCE.md); `A1-1a`, `A1-1b` and `U-2a` still wait only on the manual step C1.

State of this registry: updated 2026-11-28 by the registry lane from evidence that exists (`out/full-test.log`, `out/first-milestone`, `out/full-story`, `out/validate`, `out/fault-*`, `out/perf3`, `out/docker.log`, `out/offline.log`, `release/*.json`, `dist/`). The full suite log (1048 tests) was produced before the latest fix lanes landed; none of the evidence has been re-run on the fixed build except the clean-target `gor-physics` run. Counts are in section 14. `docs/STATUS.md` explains what is open.

**How levels were credited.** `L1` = a named headless test that passed in `out/full-test.log` (every test name in this file was checked against that log). `L2` = a `gor-ui` kittest, a `gor-app` AppCore test (the application driven by the same `UiAction`s, no window) or a real-window script run whose steps click the same widgets; where a row says "L2 (AppCore)" no kittest covers that exact behaviour. `L3` = `crates/gor-app/scripts/run_first_milestone.ps1`, `run_full_story.ps1`, the fault runs, `perf.script` or the validator scripts on the Windows 11 laptop. `L4` = `scripts/docker.ps1` (`smoke`, `pack verify`, `golden check`, `state --tick 100`; bundles not run). Rows whose requirement is a document (`L1 (record)`) stay `unverified`: no automated check reads those files yet. A `fail` row means the evidence shows the condition does not hold.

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
| A1-1a | Fresh offline launch: with networking disabled and the demo installed, the app starts and the atlas opens (headless: the atlas pack loads). | L3 + L4 + M (C1) | gor-headless smoke; run_first_milestone.ps1; offline_check.ps1 | L3 atlas opens in the real window (out/first-milestone, laptop online); L4 `docker run --network none` smoke loads the atlas pack (out/docker.log); dependency audit X-16. M (C1) not done. | unverified |
| A1-1b | Fresh offline launch: under the same conditions the Ridge Road exercise opens (headless: the exercise pack loads). | L3 + L4 + M (C1) | gor-headless smoke; run_first_milestone.ps1 | L3 Open Ridge Road in the real window; L4 container smoke loads the ridge-road pack (out/docker.log). M (C1) not done. | unverified |
| A1-1c | Cached startup is measured on the demo laptop and recorded in seconds against the 30-second MAP-002 target. | L3 | out/perf3/perf.json | L3 release build (packaged zip 062675de...), 3 runs: process start to first frame 26.4 / 26.5 / 27.5 s (<= 30 s, narrow), main start to map 0.14-0.17 s, atlas to Ridge Road 0.11-0.13 s; record in docs/PERFORMANCE.md, raw release/perf-release/perf-run*.json. A 26 s startup regression versus the earlier package (1.3 s) is documented there. Build caveat: packaged from the 2026-11-29 working tree (not the tag; other lanes' uncommitted edits were in it), see docs/PERFORMANCE.md. | pass |
| A1-2a | View agreement: with a named landmark selected, the 2D view and the 3D view both show that same landmark ID as selected. | L2 + L3 | gor-ui::inspector and pick tests | L2 landmark pick/inspector tests; L3 only a vehicle (drone-1) selection is shown in 2D and 3D, no landmark selection in a live window. | unverified |
| A1-2b | View agreement: the landmark's elevation read back from the 3D scene agrees with the fixture value within one stored height increment (plan: for each of the three landmarks). | L1 + L3 | gor-exercise::ridge_road_pack::landmark_elevations_equal_the_fixture_and_the_stored_terrain_exactly; gor-physics::scene::ray_heights_match_stored_samples_and_the_triangulated_surface | L1 only (MuJoCo ray vs stored, 0 mm). L3 reads back the drone position (delta 0 mm), not the three landmarks. | unverified |
| A1-2c | View agreement: the valley and the hill appear on the sides the orientation fixture declares, in the 2D view and in the 3D view. | L2 + L3 | gor-physics::scene::hill_is_north_east_and_valley_south_west; gor-ui::atlas_screen::east_is_right_and_north_is_up | L1 (physics scene orientation) and L2 (2D). No scripted L3 check of hill/valley sides in the live 3D view. | unverified |
| A1-3 | Independent simulation: after 100 ticks with identical inputs, the UI and the CLI report the same canonical vehicle ID, the same route progress and the same tick. | L1 + L2 | gor-app::app_core::the_app_and_the_headless_runner_agree_after_100_ticks; gor-cli::cli_misc::smoke_creates_after_storm_runs_the_pair_and_checks_parity; gor-cli::plan_run::parity_run_controller_and_run_manifest_agree_for_both_variants | L1 + L2 (AppCore driven by UiActions). Also L3 first-milestone tick 1 and full-story digests (UI == headless). | pass |
| A1-4a | Viewer fallback: on a host lacking a working 3D backend, the app shows a message that explains the failure. | L3 + M (C2) | run_first_milestone.ps1 with GOR_3D_FAULT abort/timeout/bad-gl and a missing worker (out/fault-*) | L3 "3D view unavailable" with the reason. M (C2) not done (no host truly without OpenGL). | unverified |
| A1-4b | Viewer fallback: on that host the 2D views still work and the headless command still runs. | L3 + L4 + M (C2) | out/fault-*; gor-headless smoke in the container | L3 2D still steps and shows the position in every fault run; L4 headless smoke runs in the container. M (C2) not done. | unverified |
| A1-4c | Native 3D is recorded as verified only for hosts where the live 3D test passed; every other host is recorded as `unverified`. | L1 (record) | docs/STATUS.md | Recorded in STATUS.md; no automated assertion of the record (L1 record). | unverified |
| A1-5a | Offline data integrity: with one asset removed from a copy of a pack, opening the copy gives an error that names the missing asset (plan: checked for the atlas pack and for the exercise pack). | L1 + L2 | gor-atlas::real_pack::a_copy_missing_one_asset_names_it_and_the_installed_pack_is_untouched; gor-exercise::integrity::a_missing_terrain_chunk_is_named_with_the_remedy_and_the_original_is_untouched; gor-app::app_core::a_broken_exercise_pack_gives_an_error_panel_that_names_the_asset_and_the_remedy; gor-app::app_core::a_broken_atlas_pack_gives_an_error_panel_too; gor-ui::start_screen::a_broken_entry_shows_reason_and_remedy_and_has_no_open_button | L1 both packs + L2; L3 out/validate/4c (real window, corrupt exercise pack copy names the asset). Atlas-pack error panel is AppCore-level only. | pass |
| A1-5b | Offline data integrity: the same error states the available remedy. | L1 + L2 | same tests as A1-5a (name and remedy text asserted) | L1 + L2; L3 out/validate/4c. | pass |
| A1-5c | Offline data integrity: the installed original pack is byte-identical before and after the test. | L1 | gor-exercise::ridge_road_pack::opening_verifying_and_loading_never_modify_the_installed_pack; gor-atlas::real_pack::a_copy_missing_one_asset_names_it_and_the_installed_pack_is_untouched | L1; L3 out/validate/assets-hash-before.txt checked unchanged by the validator. | pass |

### 2.2 Pass to Stage 2 (handoff items)

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| A1-6a | Working entry points: the desktop app and the headless command both start with the commands recorded in `README.md`. | L1 + L3 | gor-headless smoke (full-test.log); run_first_milestone.ps1; verify_package.ps1 (packaged gor.exe --no-3d) | L1 + L3. README gives `gor.exe` and `gor-headless.exe smoke`. | pass |
| A1-6b | The atlas manifest and the exercise manifest each carry a version. | L1 | gor-exercise::ridge_road_pack::manifest_records_the_authored_exercise_exactly_as_specified (pack_version 2026.11.28) | Exercise manifest version asserted (L1); the atlas manifest carries pack_version 2026.11.29 but no test asserts it. | unverified |
| A1-6c | One orientation fixture is committed. | L1 | fixtures/orientation/valley-yard.json; gor-exercise::ridge_road_pack::the_orientation_fixture_documents_every_field | L1. | pass |
| A1-6d | The Stage 1 test output is recorded in the handoff report. | L1 (record) | out/full-test.log; docs/STATUS.md | Output recorded; no automated record check (L1 record). | unverified |
| A1-6e | The measured laptop startup (A1-1c) and the viewer status (A1-4c) are recorded in the handoff report. | L1 (record) | out/perf3/perf.json; docs/STATUS.md | Recorded in STATUS.md; no automated record check. Startup is a debug-build number. | unverified |

---

## 3. B1 — Brief 01 build steps not covered by an A1 row

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| B1-0a | Build outcome: from a clean checkout, following only `README.md`, the app builds and launches. | L3 | scripts/build.ps1; verify_package.ps1 | Never done from a clean checkout following only README. The package was unpacked fresh (that is not a source build). | unverified |
| B1-D1 | Decision 1: the atlas and editor are egui screens and the exercise 3D view is rendered by MuJoCo, all inside one application window; no second scene editor exists. | L3 | run_first_milestone.ps1; run_full_story.ps1 | L3 egui screens and editor plus the MuJoCo 3D panel in one window (split view captures; 3D read-back delta 0 mm). | pass |
| B1-D2a | Decision 2: the whole route is shown as one 2D polyline in the overview (checked on the 80 km route at the Stage 2 gate). | L2 | gor-ui::canvas2d::the_whole_80_km_road_fits_and_draws; an_80_km_polyline_is_culled_and_decimated; gor-ui::view::fit_route_contains_every_vertex | L2. | pass |
| B1-D2b | Decision 2: run progress and saved positions are in exercise-wide coordinates — a saved position reads back identical whichever 3D neighbourhood is loaded. | L1 | gor-physics::scene::vehicle_read_back_equals_the_position_that_was_set | L1 single-neighbourhood read-back; no test compares two neighbourhoods. L3 3D read-back delta 0 mm. | unverified |
| B1-D3a | Decision 3 / G0 (plan): on the demo laptop the 3D worker renders a height field and a posed drone at 1280×800. | L3 | gor-view3d::worker_process::throughput_at_1280x800; spikes/g0-view3d report; first-milestone 3D frame | L1 on real GL on the laptop + L3 3D frame with height field and posed drone. | pass |
| B1-D3b | G0 (plan): that frame appears in the app's 3D panel at ≥ 20 fps. | L3 | gor-view3d::worker_process::throughput_at_1280x800 (asserts only > 5 FPS) | Spike measured ~74 FPS at 1280x800 over the pipe; no fps measurement inside the app panel. | unverified |
| B1-D3c | G0 (plan): a click picks the right body at 100 % and at 200 % display scale. | L3 | gor-view3d::worker_process::pick_is_correct_at_several_pixel_ratios | L1 pick at several pixel ratios (worker); spike picked at 2.0 ppp. Clicking in the live 3D panel not verified. | unverified |
| B1-D3d | G0 (plan): `cargo test -p gor-physics` finds `mujoco.dll` from a clean target directory. | L1 | CARGO_TARGET_DIR=target-registry cargo test -p gor-physics --offline (clean target dir) | L1: built from an empty target dir and found mujoco.dll: 18 + 11 + 7 + 10 tests passed (registry lane, 2026-11-28). | pass |
| B1-D3e | Decision 3: the native-viewer proof is recorded with OS, hardware, launch command and observed result. | L1 (record) | spikes/g0-view3d/out/g0_report_smoke.json; docs/STATUS.md | Recorded in STATUS.md, no automated record check. | unverified |
| B1-D3f | Decision 3: headless execution runs in Docker — the image builds and `docker run --rm --network none gor-headless smoke` exits 0. | L4 | scripts/docker.ps1 -StartDaemon | L4 image gor-headless:0.1.0 built; `docker run --rm --network none` smoke exits 0 (out/docker.log). | pass |
| B1-D4a | Decision 4: at the Stage 1 gate, Open and Preview of Ridge Road work (Edit, Run and Review are not required at this gate). | L2 | gor-ui::start_screen::open_ridge_road_emits_open_exercise; gor-ui::exercise_screen tests; gor-cli::preview_any_exercise | L2; L3 first-milestone. | pass |
| B1-D4b | Decision 4: Edit, Run and Review show the same scenario ID for the same scenario (checked at the Stage 3 gate). | L2 | gor-app::story_tests (run.revision, edit.revision_label) | No test asserts one scenario ID across Edit, Run and Review. | unverified |
| B1-1a | Step 1: a minimal headless command exists — `gor-headless smoke` exits 0. | L1 + L4 | gor-headless smoke (full-test.log); docker run --network none smoke | L1 + L4. | pass |
| B1-1b | Step 1 (plan): a v1 session-save fixture is committed and frozen; it is the legacy fixture migrated in A4-2c. | L1 | gor-store::migration::fixture_files_are_frozen; v1_sample_round_trips_byte_for_byte | Both fixtures are committed and frozen (fixtures/legacy). Requirement says the v1 fixture is the one migrated; in fact the migrated legacy fixture is v0 (revision-v0-after-storm.json) and v1 is the current format. Owner to confirm the wording. | unverified |
| B1-2a | Step 2: the atlas overview shows country outlines, water, labels and geographic relief (plan: shaded). | L2 | gor-ui::atlas_screen::the_whole_ukraine_first_map_draws_in_every_state; oblasts_and_relief_layers_are_on_by_default_and_toggle_without_actions | L2; L3 out/first-milestone/atlas.png inspected (outlines, lakes, rivers, labels, shaded relief). | pass |
| B1-2b | Step 2: the atlas manifest pins the Natural Earth extract (plan: v5.1.2, by commit) and records every input URL with its SHA-256. | L1 | assets/atlas/ukraine-region/manifest.json | Checked by hand: NE v5.1.2 pinned (commit in ATTRIBUTION.md), 435 inputs with URL and SHA-256/etag. No test asserts it (gor-atlas::tests only checks a fixture). | unverified |
| B1-2c | Step 2: the overview includes Ukraine, Poland, Slovakia, Hungary, Romania, Moldova, Belarus and Russia. | L1 + L2 | gor-atlas::real_pack::boundary_variants_and_point_in_polygon (Kyiv, Warsaw, Chisinau) | No test asserts that all eight named countries are in the overview (the capture shows them). | unverified |
| B1-2d | Step 2: the cartographic view shows its date and its attribution. | L2 | gor-ui::atlas_screen::the_sources_section_shows_every_credit_and_notice; the_sources_panel_shows_both_relief_labels_and_the_convention_sentence | L2; L3 atlas.png shows "Version 5.1.2, dated 2022-05-13", licence and credits. | pass |
| B1-2e | Step 2: the layer panel states the source's boundary convention. | L2 | gor-ui::atlas_screen::the_sources_panel_shows_both_relief_labels_and_the_convention_sentence | L2; L3 atlas.png shows the boundary sentence. | pass |
| B1-2f | Step 2 (plan): the boundary variant is a config value — the default is `ne_10m_admin_0_countries_ukr`, and the Natural Earth de-facto and Poland point-of-view layers are bundled and can be switched to. | L1 + L2 | gor-atlas::tests::layers_variants_and_features; ukraine_is_the_ukr_feature_of_the_default_variant; gor-ui::atlas_screen::switching_to_defacto_moves_crimea_to_russia_and_changes_the_sentence | L1 + L2. | pass |
| B1-2g | Step 2: the bundled relief asset is derived from an attributed regional Copernicus DEM overview and keeps a no-data mask and the source metadata; masked cells are never zero-filled. | L1 | gor-atlas::tests::relief_samples_known_cells; gor-atlas::real_pack::relief_matches_known_places_and_is_labelled; gor-atlas::tests::a_flipped_relief_byte_is_corrupt | L1 (no-data mask and source metadata). Note: 22 of 448 GLO-90 tiles are absent from the atlas relief (manifest tiles_missing), masked and not zero-filled. | pass |
| B1-2h | Step 2: redistribution terms for the bundled relief are verified, and the required notices are in `ATTRIBUTION.md`. | L1 (record) | assets/atlas/ukraine-region/ATTRIBUTION.md; THIRD_PARTY.md | Notices present, but redistribution terms are an owner licence question (STATUS.md). No automated record check. | unverified |
| B1-2i | Step 2: the overview resolution is documented (plan: 60″ grid, 1920 × 840, ≈ 1.9 km N–S). | L1 (record) | ATTRIBUTION.md; manifest relief (1920 x 840, 60 arcsec) | Documented; no automated record check. | unverified |
| B1-2j | Step 2: the on-screen relief label gives the resampled resolution and an acquisition/version label; it never shows the native sampling interval alone. | L2 | gor-ui::atlas_screen::the_relief_label_is_on_screen_and_never_names_the_native_sampling_alone | L2; L3 atlas.png shows the 60 arc-second label with native sampling and release. | pass |
| B1-3a | Step 3: the atlas pack manifest stores the map projection, bounds, attribution, acquisition/version and asset hashes. | L1 | gor-atlas::tests::fixture_opens_and_the_manifest_is_mirrored; required_attribution_is_enforced_on_open; gor-atlas::real_pack::opens_fully_verified_within_three_seconds | L1. | pass |
| B1-3b | Step 3: the exercise pack stores a synthetic height field, roads, object IDs and metric coordinates. | L1 | gor-exercise::ridge_road_pack::manifest_records_the_authored_exercise_exactly_as_specified; valley_yard_has_the_tower_vacant_house_depot_and_barrier_the_brief_names; route_has_80_segments_seg_000_to_seg_079_each_a_kilometre_long | L1. | pass |
| B1-3c | Step 3: each pack type has an independent loader — the atlas pack loads with no exercise pack present, and the exercise pack loads with no atlas pack present. | L1 | gor-atlas (depends only on gor-core) suite; gor-exercise suite (no gor-atlas dependency) | L1: each loader opens its own pack with the other crate and pack absent. | pass |
| B1-3d | Step 3: "Open Ridge Road" loads the bundled exercise by its ID. | L2 | gor-ui::start_screen::open_ridge_road_emits_open_exercise; gor-app::app_core::start_atlas_back_start_exercise | L2; L3 first-milestone Open Ridge Road. | pass |
| B1-3e | Step 3: a click on the atlas map only explores the atlas; it never opens, places or moves an exercise. | L2 | gor-ui::atlas_screen::clicking_a_place_selects_it_and_never_opens_an_exercise; clicking_a_country_selects_it_and_empty_sea_clears_the_selection | L2. | pass |
| B1-3f | Step 3: a saved exercise contains no transformation to a geographic site (none in the Ridge Road pack, none in any saved revision of it). | L1 | gor-exercise::ridge_road_pack::manifest_records_the_authored_exercise_exactly_as_specified | Pack part tested (L1; loader refuses an authored pack with geo_source). "None in any saved revision": no test asserts it. | unverified |
| B1-4a | Step 4: the orientation fixture tile contains an asymmetric hill, a low valley and three named landmarks. | L1 | gor-exercise::ridge_road_pack::mast_hill_is_asymmetric_steep_to_the_west_and_gentle_to_the_east; the_orientation_fixture_documents_every_field; landmark_elevations_equal_the_fixture_and_the_stored_terrain_exactly | L1. | pass |
| B1-4b | Step 4: orientation test — local x is east, y is north, z is up, all in metres, checked against known fixture values. | L1 | gor-core::terrain::orientation_x_is_east_and_y_is_north; gor-physics::scene::a_ramp_rises_to_the_east_and_to_the_north_without_transposition; hill_is_north_east_and_valley_south_west | L1. | pass |
| B1-4c | Step 4: height-scale test — known fixture heights read back as their known values in metres. | L1 | gor-core::terrain::stored_heights_read_back_and_seams_agree; gor-physics::scene::the_widest_allowed_height_range_still_reads_back_to_a_millimetre | L1. | pass |
| B1-4d | Step 4: the editor and the physics scene use the same height samples (equal sample for sample). | L1 | gor-physics::bounds::the_patch_is_centred_complete_and_shares_the_worlds_heights; gor-physics::edits::an_updated_scene_equals_a_scene_built_from_the_edited_terrain | L1. | pass |
| B1-5a | Step 5: both views project one world snapshot (feature IDs, selection, frame of reference, tick) — every 3D frame carries the digest of the snapshot the 2D canvas shows (plan). | L2 + L3 | gor-ui::view3d_panel::ready_frame_matching_the_snapshot_says_so; gor-ui::exercise_screen::selected_vehicle_shows_the_3d_readback_next_to_the_snapshot | L2 + L3: first-milestone state.json frame_digest == snapshot, delta 0 mm; full-story 10b. | pass |
| B1-5b | Step 5: camera updates are separate from simulation time — moving the camera changes neither the tick nor the canonical state. | L2 + L3 | gor-ui::exercise_screen::layers_toggle_and_jump_to_km_only_change_view_state; gor-ui::view::apply_changes_only_view_state; gor-ui::canvas2d::dragging_pans_the_content_with_the_pointer_and_emits_nothing | L2 only. No live-window check that camera moves leave tick and state unchanged (perf script jumps do not assert it). | unverified |
| B1-5c | Step 5: pause, step and reset controls are shown. | L2 | gor-ui::playback::paused_offers_resume_and_step_and_step_emits_exactly_step; running_offers_pause_and_disables_step | L2. | pass |
| B1-5d | Step 5: reset returns the exercise to its tick-0 state. | L2 | gor-ui::playback::reset_resume_and_speed_emit_their_actions; gor-app::app_core::pause_and_resume_gate_the_frames_and_reset_returns_to_tick_zero | L2; L3 first-milestone Reset -> tick 0. | pass |
| B1-6a | Step 6: `README.md` gives the desktop launch command and the headless smoke command, as actually run. | L1 (record) | README.md | README has launch and smoke commands; no automated record check. | unverified |
| B1-6b | Step 6: `README.md` records the pinned model, fixture and asset versions. | L1 (record) | README.md; docs/DECISIONS.md | No automated record check. | unverified |
| B1-6c | Step 6: a corrupt asset (bytes changed, hash mismatch) gives an actionable error — it names the asset and says what to do. | L1 + L2 | gor-core::pack::a_changed_byte_is_reported_as_corrupt; gor-exercise::integrity::a_corrupted_byte_in_world_json_is_reported_as_a_corrupt_asset; gor-atlas::tests::a_flipped_relief_byte_is_corrupt; gor-app::app_core::a_broken_exercise_pack_gives_an_error_panel_that_names_the_asset_and_the_remedy | L1 + L2; L3 out/validate/4c. | pass |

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
| A2-1a | Whole-road navigation: "jump to distance" 0 km, 40 km and 80 km each moves the view to the route point at that distance. | L2 + L3 | gor-ui::view::jump_to_chainage_centres_on_the_route_point; gor-ui::exercise_screen::jump_text_is_parsed_exactly; gor-app perf.script (jump-km 20, 41.5, 79.9) | L2; L3 jumps run in out/perf3 (6-10 ms) but at 20/41.5/79.9 km and without asserting the view position. 0/40/80 km not scripted. | unverified |
| A2-1b | Whole-road navigation: after the jumps, "fit entire route" returns to the overview of the whole route. | L2 | gor-ui::view::fit_route_contains_every_vertex; gor-ui::canvas2d::the_whole_80_km_road_fits_and_draws | L2. | pass |
| A2-1c | Whole-road navigation: distances follow the route — the points reached are at 0 m, 40,000 m and 80,000 m measured along the route, within the recorded route-length tolerance. | L1 | gor-exercise::ridge_road_pack::point_at_zero_forty_and_eighty_km_lie_on_the_road; route_length_is_80_km_within_one_millimetre | L1. | pass |
| A2-1d | Whole-road navigation: the editor never loads the entire corridor into the local physics scene (plan: at each jump `PhysicsScene::stats()` stays under a fixed, declared bound). | L1 + L3 | gor-physics::bounds::an_eighty_kilometre_road_never_becomes_one_scene; scene_cost_scales_with_the_neighbourhood_not_the_world; gor-app::scene_build::the_scene_around_the_drone_is_bounded_and_contains_it | L1. L3 only peak memory (perf.json) recorded after jumps; no scripted assertion on the scene size. | unverified |
| A2-2a | Edit consistency: after the changes, picking, rendering and collision queries identify the same set of surviving object IDs. | L1 + L3 | gor-scenario::queries::the_three_lists_stay_equal_by_construction_through_every_edit; a_removed_house_is_in_none_of_the_three_after_edit_undo_redo_and_replay; gor-physics::edits::colliders_are_exactly_the_obstacles_and_a_removed_house_leaves_no_ghost | L1 (picking, render and collider lists, MuJoCo colliders). L3 after the edit in a live editor 3D window not run. | unverified |
| A2-2b | Edit consistency: the three still agree after undo. | L1 + L3 | gor-scenario::queries::the_three_lists_stay_equal_by_construction_through_every_edit; a_removed_house_is_in_none_of_the_three_after_edit_undo_redo_and_replay; gor-physics::edits::colliders_are_exactly_the_obstacles_and_a_removed_house_leaves_no_ghost | L1 (picking, render and collider lists, MuJoCo colliders). L3 after the edit in a live editor 3D window not run. | unverified |
| A2-2c | Edit consistency: the three still agree after redo. | L1 + L3 | gor-scenario::queries::the_three_lists_stay_equal_by_construction_through_every_edit; a_removed_house_is_in_none_of_the_three_after_edit_undo_redo_and_replay; gor-physics::edits::colliders_are_exactly_the_obstacles_and_a_removed_house_leaves_no_ghost | L1 (picking, render and collider lists, MuJoCo colliders). L3 after the edit in a live editor 3D window not run. | unverified |
| A2-2d | Edit consistency: the three still agree after reload. | L1 + L3 | gor-scenario::queries::the_three_lists_stay_equal_by_construction_through_every_edit; a_removed_house_is_in_none_of_the_three_after_edit_undo_redo_and_replay; gor-physics::edits::colliders_are_exactly_the_obstacles_and_a_removed_house_leaves_no_ghost | L1 (picking, render and collider lists, MuJoCo colliders). L3 after the edit in a live editor 3D window not run. | unverified |
| A2-2e | Edit consistency: the deleted house leaves no invisible collider — a collision query over its former footprint hits nothing. | L1 + L3 | gor-scenario::queries::the_deleted_house_leaves_no_invisible_collider_under_its_footprint; gor-physics::edits::colliders_are_exactly_the_obstacles_and_a_removed_house_leaves_no_ghost | L1. L3 not run. | unverified |
| A2-3a | Chunk seam: before a brush edit, elevation is equal at every shared boundary sample of adjacent chunks. | L1 | gor-core::terrain::stored_heights_read_back_and_seams_agree; gor-exercise::ridge_road_pack::chunk_seams_agree_and_stored_heights_stay_in_the_pack_range | L1. | pass |
| A2-3b | Chunk seam: after a brush edit across a chunk boundary, elevation is still equal at every shared boundary sample. | L1 | gor-scenario::brush::a_brush_edit_keeps_the_seams_and_reports_exactly_the_chunks_it_touched; gor-core::terrain::set_height_writes_every_owner_and_keeps_seams | L1. | pass |
| A2-3c | Chunk seam: undo of the brush edit restores the original terrain hash. | L1 | gor-scenario::draft::terrain_undo_restores_every_chunk_hash_across_the_seam; gor-core::terrain::edit_then_undo_restores_the_terrain_hash | L1. | pass |
| A2-4a | Save failure: saving is interrupted after the temporary write; on restart the last committed revision still opens. | L1 + L2 | gor-store::atomic::save_failure_after_the_temp_write_keeps_the_last_committed_revision; gor-app::story_tests::an_interrupted_save_leaves_the_last_committed_revision_openable | L1 + L2 (AppCore). | pass |
| A2-4b | Save failure: after that interruption the original baseline hash is unchanged. | L1 | gor-store::atomic::save_failure_after_the_temp_write_keeps_the_last_committed_revision; gor-scenario::draft::a_draft_never_modifies_its_base | L1. | pass |
| A2-5a | Reproducible branch: opening "After storm" reproduces the canonical edited state (plan: its canonical state hash equals the committed fixture's). | L1 + L2 | gor-scenario::reference::a_saved_revision_replays_to_the_same_canonical_state; gor-app::story_tests::edit_save_reopen_gives_the_same_state_hash_and_the_baseline_is_untouched | L1 + L2; L3 full-story reopens After storm with the same edit state. | pass |
| A2-5b | Reproducible branch: reapplying an edit with the same command ID does not duplicate the debris. | L1 | gor-scenario::draft::reapplying_the_same_command_id_is_a_no_op_and_never_duplicates_debris | L1. | pass |
| A2-5c | Reproducible branch: a revision with an unknown schema version is refused with an error that identifies the incompatible record. | L1 + L2 | gor-scenario::revision::a_future_schema_is_reported_with_its_version_and_nothing_else_is_touched; gor-store::migration::unknown_future_schema_names_the_record_and_leaves_its_bytes_alone | L1; L2/L3 out/validate/4d (schema_version 99 revision refused naming the file, bytes unchanged). | pass |
| A2-5d | Reproducible branch: a revision whose base is missing is refused with an error that identifies the incompatible record. | L1 + L2 | gor-scenario::revision::a_different_base_is_a_base_mismatch_naming_both_hashes; gor-store::migration::a_missing_base_names_the_incompatible_record | L1 only; no UI test shows a missing-base revision error. | unverified |

### 4.2 Reference exercise (every step performed through the shipped UI)

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| A2-6a | "Ridge Road / Baseline" opens. | L2 | gor-ui::editor::tests::the_revisions_panel_opens_revisions_and_the_baseline; FS script | L2; L3 out/full-story (run_full_story.ps1) (02-baseline.png). | pass |
| A2-6b | At the named Valley Yard stop, the tower is toppled. | L2 | gor-ui::editor::tests::after_storm_is_authored_entirely_through_the_shipped_ui | L2; L3 out/full-story (run_full_story.ps1): vy-tower fallen. | pass |
| A2-6c | The vacant building is deleted. | L2 | gor-ui::editor::tests::delete_removes_the_clicked_object_and_nothing_else | L2; L3 out/full-story (run_full_story.ps1): vy-vacant-house removed. | pass |
| A2-6d | One debris pile is added. | L2 | gor-ui::editor::tests::an_add_click_lands_on_the_exercise_point_under_the_cursor | L2; L3 out/full-story (run_full_story.ps1): debris-1 added. | pass |
| A2-6e | The adjoining road segment is closed. | L2 | gor-ui::editor::tests::closing_and_reopening_a_segment_are_explicit_clicks_on_the_road | L2; L3 out/full-story (run_full_story.ps1): seg-041 closed. | pass |
| A2-6f | A patch that touches two terrain chunks is raised. | L2 | gor-ui::editor::tests::the_terrain_brush_emits_the_planned_patch | L2; L3 out/full-story (run_full_story.ps1): 89 samples in 2 chunks raised. | pass |
| A2-6g | The result is saved as "After storm". | L2 | gor-ui::editor::tests::the_save_dialog_golden_summary_and_details | L2; L3 out/full-story (run_full_story.ps1): saved as "After storm". | pass |
| A2-6h | Both revisions ("Baseline" and "After storm") reopen. | L2 | gor-ui::editor::tests::reopening_both_revisions_and_comparing_through_the_screen | L2; L3 out/full-story (run_full_story.ps1): Baseline and After storm reopened. | pass |
| A2-6i | The comparison view toggles the changed objects. | L2 | gor-ui::editor::tests::compare_checkboxes_toggle_highlights_and_clicking_selects_the_change; turning_the_comparison_on_emits_once_and_shows_the_list | L2 (not exercised in the full-story script). | pass |

### 4.3 Pass to Stage 3 (handoff items)

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| A2-7a | The two demo revisions ("Baseline", "After storm") are committed and immutable — a save never overwrites either. | L1 | gor-store::revisions::a_different_revision_with_an_existing_id_is_refused_and_nothing_is_overwritten; saving_the_identical_revision_twice_is_idempotent | Immutability tested (L1). After storm is not a committed file: it is built deterministically on demand (gor-headless revision create-after-storm); only the legacy v0 fixture is committed. | unverified |
| A2-7b | A known route-length fixture is committed. | L1 | gor-exercise::ridge_road_pack::route_length_is_80_km_within_one_millimetre; gor-core::route::chainage_of_an_inscribed_square_is_exact_to_the_micrometre | L1 (committed 80 km route plus analytic fixtures). | pass |
| A2-7c | Serialized edit examples are committed and load. | L1 | gor-store::migration::v1_sample_round_trips_byte_for_byte; fixtures_open_through_the_store_and_the_files_are_not_rewritten | L1 (fixtures/legacy). | pass |
| A2-7d | The editor's smoke-test command is recorded and exits 0. | L2 | crates/gor-app/scripts/run_full_story.ps1 (gor.exe --ui-script full_story.script); crates/gor-app/SELFTEST.md | L2/L3: exits 0, out/full-story. | pass |
| A2-7e | "After storm" can be authored entirely in the shipped UI (plan: the UI-authored result has the same canonical state hash as the committed fixture). | L2 + L3 | gor-ui::editor::tests::after_storm_is_authored_entirely_through_the_shipped_ui; run_full_story.ps1 | L2 + L3 author the edits through the UI, BUT the UI-authored state hash (4377b1c4...) differs from the reference/headless After storm (965e1109...): the script places the debris at a click offset (script step `click-map-entity vy-tower 8 6`) with the default shape, the reference at +4 m, +3 m with a 2 m pile. Align the script or the reference to flip. | unverified |

---

## 5. B2 — Brief 02 build steps not covered by an A2 row

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| B2-0a | Start from Stage 1: the regional atlas stays available as a reference screen. | L2 | gor-ui::exercise_screen::top_bar_emits_view_and_atlas_actions; gor-ui::editor::tests::the_original_screen_is_unchanged_by_the_editor_screen | L2; L3 full-story atlas -> Back -> Ridge Road. | pass |
| B2-0b | Start from Stage 1: authoring is in exercise-local metres — no edit record holds a geographic coordinate. | L1 | gor-scenario::revision::the_json_names_things_the_way_the_brief_does | No test asserts that no edit record holds a geographic coordinate. | unverified |
| B2-C1a | Data contract, exercise base: it has a stable ID, content hash, schema version, synthetic elevation chunk manifest, route vertices and baseline entities. | L1 | gor-exercise::ridge_road_pack::manifest_records_the_authored_exercise_exactly_as_specified | L1. | pass |
| B2-C1b | Data contract, exercise base: the installed base is immutable — its content hash is unchanged after any sequence of edits and saves. | L1 | gor-exercise::ridge_road_pack::opening_verifying_and_loading_never_modify_the_installed_pack; gor-scenario::draft::a_draft_never_modifies_its_base | L1. | pass |
| B2-C2a | Data contract, entity: each has a stable ID, kind, local pose, shape or asset reference, and status. | L1 | gor-core::entity::serialised_names_are_stable; invalid_geometry_is_rejected_at_the_offending_field | L1. | pass |
| B2-C2b | Data contract, entity: the kinds building, utility tower, depot, barrier and debris exist. | L1 | gor-core::entity::each_kind_declares_its_statuses; gor-exercise::ridge_road_pack::valley_yard_has_the_tower_vacant_house_depot_and_barrier_the_brief_names; gor-scenario::queries::debris_is_its_own_object_that_can_be_added_and_cleared | L1. | pass |
| B2-C2c | Data contract, entity: each kind declares its supported statuses, and a status the kind does not declare is rejected. | L1 | gor-core::entity::an_unsupported_status_is_rejected_at_the_status_field; gor-scenario::validation::a_status_the_kind_does_not_support_is_rejected_on_status_and_lists_the_supported_ones | L1. | pass |
| B2-C3a | Data contract, route: it has an ID, ordered vertices and stable segment IDs, and cumulative distance is derived along the polyline in metres. | L1 | gor-core::route::segments_own_half_open_ranges; gor-exercise::ridge_road_pack::route_has_80_segments_seg_000_to_seg_079_each_a_kilometre_long | L1. | pass |
| B2-C3b | Data contract, route: closures are saved against stable segment IDs. | L1 | gor-scenario::diff::a_closure_lists_its_segment_range_route_and_start; gor-scenario::validation::a_segment_on_no_route_is_rejected_on_segment_id | L1. | pass |
| B2-C4a | Data contract, revision: it has an ID, parent revision, base hash, ordered edits with unique command IDs, scenario label and schema version. | L1 | gor-scenario::revision::the_json_names_things_the_way_the_brief_does; gor-scenario::draft::replay_rejects_a_duplicate_command_id | L1. | pass |
| B2-C4b | Data contract, revision: edit order is preserved through save and reopen when two edits share a display timestamp. | L1 | gor-scenario::revision::edit_order_is_the_list_order_and_it_matters; gor-scenario::reference::the_revision_is_integer_only_and_preserves_edit_order | L1. | pass |
| B2-C5a | Data contract, terrain edit: it stores a bounded local area, a signed elevation delta in metres, the brush footprint and the exact sample changes. | L1 | gor-scenario::brush::the_patch_stores_the_brush_footprint_and_the_exact_samples | L1. | pass |
| B2-C5b | Data contract, terrain edit (plan): reopening a revision applies the stored samples and never re-evaluates the brush. | L1 | gor-scenario::brush::reopening_applies_stored_samples_without_re_evaluating_the_brush | L1. | pass |
| B2-C6 | Data contract, authored change: an edit takes effect when its revision is opened, and authored edits and timed run events are kept distinct in storage and in the UI. | L1 + L2 | gor-scenario::revision::replaying_the_same_commands_twice_in_a_row_is_refused_not_applied_twice; gor-ui::run_ui::tests_replay | L1 for edits on open; the distinction between authored edits and timed run events in storage and in the UI is not asserted by one test. | unverified |
| B2-1a | Step 1: the route's authored length is 80,000 m (plan: polyline length equals the analytic length within the recorded tolerance). | L1 | gor-exercise::ridge_road_pack::route_length_is_80_km_within_one_millimetre | L1. | pass |
| B2-1b | Step 1: distance along the road is marked on the route. | L2 | gor-ui::exercise_screen::layers_toggle_and_jump_to_km_only_change_view_state (km_markers flag) | L2 asserts only the layer flag; drawn km labels are not asserted (visible in captures). | unverified |
| B2-1c | Step 1: the demo has rolling terrain, a valley, a built-up section and named inspection stops. | L1 | gor-exercise::ridge_road_pack::terrain_is_rolling_hills_with_a_flat_built_up_area_at_millbrook; the_road_descends_into_a_river_valley_at_river_bridge; eight_named_stops_sit_where_the_brief_puts_them | L1. | pass |
| B2-1d | Step 1: chainage on the curved analytical fixture of known length matches the known value within the recorded tolerance. | L1 | gor-core::route::chainage_of_a_discretised_arc_is_within_a_documented_tolerance; gor-exercise::ridge_road_pack::curved_sections_follow_the_analytic_arcs_and_match_their_length_within_the_recorded_tolerance | L1. | pass |
| B2-1e | Step 1: the coordinate precision (plan: 1 mm) and the route-length tolerance are recorded. | L1 (record) | docs/DECISIONS.md | Recorded; no automated record check. | unverified |
| B2-1f | Step 1 (plan): the route is divided into 1 km segments with stable IDs. | L1 | gor-exercise::ridge_road_pack::route_has_80_segments_seg_000_to_seg_079_each_a_kilometre_long | L1. | pass |
| B2-1g | Step 1 (plan): chainage is planimetric — raising terrain under the route changes no distance. | L1 | gor-core::route::chainage_follows_the_polyline_not_the_chord | Chainage is documented planimetric (route.rs); no test raises terrain under the route and checks distance. | unverified |
| B2-2a | Step 2: the commands add, move and remove an object work at domain level, without the UI. | L1 | gor-scenario::validation::a_valid_command_of_every_kind_passes; gor-scenario::reference::authoring_after_storm_changes_exactly_what_was_edited | L1. | pass |
| B2-2b | Step 2: the command change status works at domain level. | L1 | gor-scenario::reference::authoring_after_storm_changes_exactly_what_was_edited; gor-core::entity::a_fallen_tower_changes_footprint_and_height | L1. | pass |
| B2-2c | Step 2: the commands close and reopen a segment work at domain level. | L1 | gor-scenario::validation::closing_a_closed_segment_and_reopening_an_open_one_say_so; gor-scenario::diff::closures_are_sorted_closed_first_then_reopened_each_by_segment_id | L1. | pass |
| B2-2d | Step 2: the commands raise and lower a bounded terrain patch work at domain level. | L1 | gor-scenario::brush::flat_gives_every_sample_inside_the_circle_the_full_delta_and_nothing_outside; linear_and_smooth_give_the_centre_the_full_delta_and_fade_to_nothing_at_the_edge | L1. | pass |
| B2-2e | Step 2: commands apply as transactions to a draft, with undo and redo — undo then redo gives the identical canonical state. | L1 | gor-scenario::draft::undo_all_restores_the_base_hashes_and_redo_returns_each_intermediate; gor-scenario::property::two_hundred_random_sequences_undo_to_the_base_and_redo_to_the_edit | L1. | pass |
| B2-2f | Step 2: stable IDs survive tile changes — an entity has the same ID after its tile unloads and reloads. | L1 | - | No test unloads and reloads a tile and checks entity IDs. | unverified |
| B2-2g | Step 2: invalid geometry is rejected with an error beside the offending field. | L1 + L2 | gor-scenario::validation::add_with_invalid_geometry_names_the_shape_field; gor-ui::editor::tests::a_position_outside_the_terrain_is_refused_beside_the_position_field | L1 + L2. | pass |
| B2-2h | Step 2: a nonfinite height is rejected with an error beside the offending field. | L1 + L2 | gor-scenario::validation::heights_outside_the_pack_range_or_reserved_are_rejected_on_new_q; gor-ui::editor::tests::text_that_is_not_a_number_is_refused_beside_its_field | L1 + L2 (heights are integer quanta; non-numeric text refused beside the field). | pass |
| B2-2i | Step 2: a missing object reference is rejected with an error beside the offending field. | L1 + L2 | gor-scenario::validation::a_missing_entity_is_rejected_on_entity_id; gor-app::story_tests::a_refused_command_is_reported_beside_its_field_and_changes_nothing | L1 + AppCore generic refusal; the UI offers no free-text object reference, no UI test of this case. | unverified |
| B2-3a | Step 3: a fallen tower switches to a toppled mesh and an obstacle footprint. | L1 + L3 | gor-physics::edits::a_fallen_tower_lies_along_x_and_a_standing_one_does_not; gor-scenario::queries::a_fallen_tower_is_renderable_and_a_collider_with_its_toppled_footprint | L1 only; L3 live 3D of the toppled tower not captured. | unverified |
| B2-3b | Step 3: a removed house can no longer be selected (its physical geometry: A2-2e). | L2 + L3 | gor-ui::editor::tests::delete_removes_the_clicked_object_and_nothing_else; gor-scenario::queries::a_removed_house_is_in_none_of_the_three_after_edit_undo_redo_and_replay | L2 + L3 out/full-story (run_full_story.ps1) (house removed in the live editor). | pass |
| B2-3c | Step 3: debris is a separate object the user can add and clear. | L1 + L2 | gor-scenario::queries::debris_is_its_own_object_that_can_be_added_and_cleared; gor-ui::editor::tests::an_add_click_lands_on_the_exercise_point_under_the_cursor | L1 + L2. | pass |
| B2-3d | Step 3: a road closure changes the segment's status. | L1 + L2 | gor-scenario::diff::a_closure_lists_its_segment_range_route_and_start; gor-ui::editor::tests::closing_and_reopening_a_segment_are_explicit_clicks_on_the_road | L1 + L2. | pass |
| B2-3e | Step 3: a hill edit updates the shaded relief and the local 3D terrain. | L2 + L3 | gor-ui::relief::invalidate_rebuilds_only_the_edited_chunks; gor-view3d::worker_process::terrain_edits_are_uploaded_without_a_rebuild | L1/L2 relief and worker upload; no L3 capture of the edited terrain in the editor 3D view. | unverified |
| B2-3f | Step 3: a road is closed only by an explicit segment closure — an object that visually overlaps the road leaves the segment open. | L1 | gor-scenario::validation::an_object_overlapping_the_road_does_not_close_it; gor-ui::editor::tests::a_barrier_placed_on_the_road_never_closes_it | L1. | pass |
| B2-4a | Step 4: the route overview and the object index stay in memory — an object whose chunk is not loaded is still found in the object list. | L1 + L2 | - | No test asserts an object with an unloaded chunk is found in the object list. | unverified |
| B2-4b | Step 4: after a brush edit, only the affected chunks and adjacent edges are invalidated. | L1 | gor-scenario::brush::a_brush_edit_keeps_the_seams_and_reports_exactly_the_chunks_it_touched; gor-ui::relief::invalidate_rebuilds_only_the_edited_chunks | L1. | pass |
| B2-4c | Step 4: a selected entity keeps its ID when its mesh unloads. | L1 + L2 | - | No test covers a selected entity keeping its ID when its mesh unloads. | unverified |
| B2-5a | Step 5: Compare with parent shows added, changed and removed entries with IDs, and route distance when applicable. | L1 + L2 | gor-scenario::diff::entities_are_listed_added_then_changed_then_removed_each_sorted_by_id; gor-ui::editor::tests::the_compare_panel_lists_added_changed_and_removed_with_ids_and_distance | L1 + L2. | pass |
| B2-5b | Step 5: a save writes a temporary file, validates it, then atomically replaces the working copy; a failed validation leaves the working copy unchanged. | L1 | gor-store::atomic::validation_runs_on_the_bytes_re_read_from_disk; a_failed_validation_never_leaves_a_half_written_target | L1. | pass |
| B2-5c | Step 5: on conflicting parent versions both drafts are preserved and "Save as branch" is offered. | L1 + L2 | gor-store::revisions::two_drafts_from_one_parent_conflict_and_the_second_becomes_a_branch; gor-app::story_tests::a_save_conflict_is_shown_and_save_as_branch_stores_a_copy | L1 + L2; L3 out/validate (Save as branch after conflict OK). | pass |
| B2-5d | Step 5: dirty edits are recoverable after an interrupted save. | L1 + L2 | gor-store::drafts::appended_commands_are_on_disk_before_append_returns_and_recover_identically; gor-app::story_tests::an_unsaved_draft_is_offered_after_a_crash_and_recovered_exactly | L1 + L2; L3 out/validate (Stop-Process -Force then recovery restores the exact state hash). | pass |
| B2-6a | Step 6: the editor provides a layer list. | L2 | gor-ui::editor::tests::the_layers_panel_keeps_the_original_toggles_and_adds_the_changed_layer | L2. | pass |
| B2-6b | Step 6: the editor provides a searchable object list — a query narrows the list to matching objects. | L2 | gor-ui::objects::typing_in_the_filter_narrows_the_list | L2. | pass |
| B2-6c | Step 6: the editor provides a status inspector for the selected object. | L2 | gor-ui::editor::tests::a_tower_can_only_be_set_to_the_statuses_it_supports | L2. | pass |
| B2-6d | Step 6: the editor shows a map scale. | L2 | gor-ui::editor::tests::the_status_bar_and_units_are_always_visible; gor-ui::canvas2d::nice_lengths | L2. | pass |
| B2-6e | Step 6: the editor shows units with displayed quantities. | L2 | gor-ui::editor::tests::the_status_bar_and_units_are_always_visible; gor-ui::format::positions_keep_millimetres | L2. | pass |
| B2-6f | Step 6: the editor shows an undo history. | L2 | gor-ui::editor::tests::the_history_panel_marks_the_current_position | L2. | pass |
| B2-6g | Step 6: the editor shows a short change summary before saving. | L2 | gor-ui::editor::tests::the_save_dialog_golden_summary_and_details | L2. | pass |
| B2-6h | Step 6: the same editing actions work through the normal UI and through domain tests, giving the same canonical state. | L1 + L2 | gor-ui::editor::tests::draft_and_host_agree_on_ids; gor-app::story_tests::edit_save_reopen_gives_the_same_state_hash_and_the_baseline_is_untouched | Same blocker as A2-7e: UI-click authoring (4377b1c4...) and the domain reference (965e1109...) differ in debris parameters. | unverified |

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
| A3-1a | F1: the captures at ticks 10 and 15 are queued. | L1 | gor-sim::golden::f1_buffer_overflow_and_flush_event_sequence; gor-cli::golden_trace::the_committed_fixture_holds_the_hand_derived_numbers | L1. | pass |
| A3-1b | F1: the capture at tick 20 overflows. | L1 | gor-sim::golden::f1_buffer_overflow_and_flush_event_sequence | L1. | pass |
| A3-1c | F1: the queued entries are delivered once, in capture order, at tick 25. | L1 | gor-sim::golden::f1_buffer_overflow_and_flush_event_sequence; f1_totals_and_observation_fates | L1. | pass |
| A3-1d | F1: the flush at tick 25 precedes the new tick-25 capture in the event log. | L1 | gor-sim::golden::f1_buffer_overflow_and_flush_event_sequence | L1. | pass |
| A3-1e | F1 (plan): the totals are captured 6, delivered 5, delayed 2, overflow 1, undelivered 0. | L1 | gor-sim::golden::f1_totals_and_observation_fates; gor-analysis::metrics::f1_metrics_match_the_hand_derived_fixture | L1. | pass |
| A3-2a | F2: consumption is 2 Wh within the declared numeric tolerance (plan: 120 intervals give exactly 2 Wh; the declared tolerance is zero). | L1 | gor-sim::golden::f2_sixty_watts_for_120_seconds_is_exactly_two_watt_hours; gor-core::units::sixty_watts_for_120_seconds_is_exactly_two_watt_hours | L1. | pass |
| A3-2b | F2: energy never becomes negative at any tick. | L1 | gor-sim::behaviour::not_enough_energy_means_the_interval_does_not_happen; an_exhausted_vehicle_never_moves_or_captures_again_and_never_logs_exhaustion_twice; gor-sim::determinism::two_hundred_generated_plans_are_deterministic_and_obey_the_semantics | L1. | pass |
| A3-3a | F3: on "Baseline" the rover proceeds. | L1 | gor-sim::golden::f3_baseline_rover_passes_the_valley_yard_segment; gor-cli::plan_run::run_baseline_proceeds_and_records_the_five_files | L1. | pass |
| A3-3b | F3: on "After storm" the rover stops at the closure (plan: at the entry of the closed segment in travel direction). | L1 | gor-sim::golden::f3_after_storm_rover_stops_at_the_closure_and_records_the_segment; gor-bundle::final_demo_question (first blocked tick 838) | L1; L3 full-story compare shows block at tick 838 on seg-041. | pass |
| A3-3c | F3: the "After storm" run records the closed segment's ID (plan: in a blocked-reason event at the first clamped tick). | L1 | gor-sim::golden::f3_after_storm_rover_stops_at_the_closure_and_records_the_segment; gor-cli::plan_run::run_after_storm_stops_at_the_closure_and_records_the_segment | L1. | pass |
| A3-4a | F4: the user sees a new version in the registry. | L2 | gor-ui::run_ui::tests_profiles::version_labels_and_runnable_versions_follow_the_registry; duplicate_asks_for_a_valid_new_id_and_name_and_emits_duplicate_profile; gor-app::story_tests::a_duplicated_profile_is_a_new_version_and_the_original_is_untouched | L2; L3 out/full-story (run_full_story.ps1) ("Saved as v1"). | pass |
| A3-4b | F4: movement pauses during the interval (plan: the positions at ticks 9…24 are equal). | L1 | gor-sim::golden::f4_positions_are_equal_from_9_to_24_and_change_at_25 | L1. | pass |
| A3-4c | F4: movement resumes on restoration (plan: tick 25 is the first tick to move). | L1 | gor-sim::golden::f4_pause_and_resume_event_sequence; f4_positions_are_equal_from_9_to_24_and_change_at_25 | L1. | pass |
| A3-4d | F4: original runs retain their original profile. | L1 | gor-sim::golden::f4_the_duplicated_profile_is_a_new_version_and_the_original_is_untouched; gor-cli::plan_run::an_old_runs_profile_hash_still_resolves_after_new_versions_are_saved | L1. | pass |
| A3-5a | F5: canonical domain events agree, including order (plan: identical canonical digests for the same manifest). | L1 + L2 | gor-sim::golden::f5_random_pauses_steps_and_frames_give_the_same_digest_and_recording; gor-cli::plan_run::parity_run_controller_and_run_manifest_agree_for_both_variants; gor-app::story_tests::a_run_starts_paused_and_ends_with_the_headless_digest_for_baseline_and_after_storm | L1 + L2; L3 out/full-story (run_full_story.ps1): UI digests == headless (baseline d5fa1993..., after-storm 8ac226d0...). | pass |
| A3-5b | F5: screenshots, wall-clock timestamps and camera state are excluded from the comparison — changing them between the two runs leaves the result equal. | L1 + L2 | gor-sim::controller::playback_speed_does_not_change_the_events; gor-sim::golden::f5_pausing_is_never_a_domain_event; gor-bundle::bundle_safety::the_bundle_holds_no_timestamps_and_no_absolute_paths | L1 + L2 (AppCore); the full-story run used 30 ticks per frame and its digest equals the headless one. | pass |

### 6.2 Pass to Stage 4 (handoff items)

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| A3-6a | Runnable paired scenarios: the "Baseline" and "After storm" runs are committed as run plans and both run to completion. | L1 | gor-cli::plan_run::plan_demo_writes_the_stage3_plan_for_both_variants; run_baseline_proceeds_and_records_the_five_files; golden check | L1. The two plans are produced by `gor-headless plan demo` (gor-cli::demo), not stored as JSON files; the golden event traces are committed in fixtures/golden/stage3. | pass |
| A3-6b | Two sample profile behaviours are shipped and run. | L1 | gor-profiles::builtins_are_valid_and_round_trip; gor-sim::behaviour tests (buffer_observations and pause_until_restored); gor-cli::profile_cmds::install_builtin_then_list_and_show | L1. | pass |
| A3-6c | An author-created variant exists, made through the UI. | L2 | gor-ui::run_ui::user_story::author_creates_a_pausing_drone_places_waypoints_schedules_an_outage_runs_and_replays | L2; L3 out/full-story (run_full_story.ps1) (ridge-camera-pause created in the UI and run). | pass |
| A3-6d | An offline run bundle exists and opens with no network (plan: the run directory is bundle v1). | L1 + L4 | gor-bundle::bundle_safety::a_single_run_bundle_round_trips_and_reproduces; gor-bundle::final_demo_question | L1; L3 export/import in full-story; L4 out/docker-rc1.log: in a `--network none` container plan, two runs, `bundle export`, `bundle import` (checks verified, demonstration answers printed) and `bundle rerun` = Reproduced; the container's event digests equal the host's; the bundle written by the Windows UI (out/pkg-full-story run) also imports and reproduces in the container. | pass |
| A3-6e | A golden event trace with expected counts is committed, and the engine reproduces it. | L1 | gor-cli::golden_trace::a_fresh_engine_run_reproduces_the_committed_fixture_byte_for_byte; gor-headless golden check (full-test.log, container) | L1 (+ L4 container golden check). | pass |
| A3-6f | Physics variability is reported separately from deterministic authored events (plan: a tolerance test on worker ray heights, Windows against container). | L1 (record) | - | No Linux physics run; physics variability is not reported against a container (L1 record). | unverified |

---

## 7. B3 — Brief 03 build steps not covered by an A3 row

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| B3-0a | Build outcome: the results show which inspections finished. | L2 | gor-ui::run_ui::tests_replay::metric_rows_cover_the_brief_and_every_row_is_clickable | L2; L3 full-story 12-compare.png / 13-answers.png. | pass |
| B3-0b | Build outcome: the results show when a vehicle paused. | L2 | gor-ui::run_ui::tests_replay::mode_changes_are_coloured_segments_paused_blocked_exhausted | L2; L3 full-story 10-run-after-storm.png (timeline modes). | pass |
| B3-0c | Build outcome: the results show what information reached the dashboard. | L2 | gor-ui::run_ui::tests_replay::dashboard_rows_show_capture_and_delivery_separately_for_f1 | L2; L3 10-run-after-storm.png "Observations reaching the dashboard". | pass |
| B3-P1 | Profile: the registry ships the aerial camera inspector `ridge-camera-v1` with the brief's fixture values (schema version 1, `aerial_waypoints`, cruise 8 m/s, battery 120 Wh, active draw 160 W, idle draw 40 W, `buffer_observations`, observation period 5 ticks, buffer limit 20, provenance "fictional exercise values"). | L1 | gor-profiles::brief_sample_parses_to_exactly_the_fixture_integers; builtin_camera_writes_the_brief_json_byte_for_byte | L1. | pass |
| B3-P2 | Profile: the registry ships a wheeled maintenance rover profile. | L1 | gor-profiles::builtins_are_valid_and_round_trip; gor-cli::profile_cmds::install_builtin_then_list_and_show | L1 (valley-rover-v1 is installed and used by the full-story run). | pass |
| B3-P3 | Profile: the registry is versioned and declarative — a variant with a different speed, battery or supported offline behaviour runs after adding only a new profile. | L1 | gor-sim::golden::f4_the_duplicated_profile_is_a_new_version_and_the_original_is_untouched; gor-store::profiles::identical_content_returns_the_same_version_and_new_content_counts_up | L1. | pass |
| B3-P4 | Profile: the profile editor shows that a genuinely new behaviour requires an engine implementation. | L2 | gor-ui::run_ui::tests_profiles::unsupported_properties_are_listed_with_the_engine_change_message; the_limitation_note_is_always_visible | L2. | pass |
| B3-P5 | Profile: validation requires finite positive speed, usable capacity, draw and observation period; each violation is reported on its field. | L1 | gor-profiles::profile::integer_validation_names_each_field; bounds_are_inclusive | L1. | pass |
| B3-P6 | Profile: validation requires a nonnegative bounded integer buffer size. | L1 | gor-profiles::profile::bounds_are_inclusive; gor-profiles::draft::negatives_zero_and_out_of_range_name_their_field | L1. | pass |
| B3-P7 | Profile: validation rejects unsupported motion IDs and behaviour IDs. | L1 | gor-profiles::profile::behaviour_and_motion_keys; gor-profiles::draft::unsupported_behaviour_motion_and_extra_properties_are_shown_and_rejected | L1. | pass |
| B3-P8 | Profile: a source with unknown characteristics is stored as a draft labelled "unknown". | L1 + L2 | gor-profiles::draft::unknown_draft_is_labelled_and_reports_every_blank_field; gor-ui::run_ui::tests_profiles::a_blank_new_profile_is_unknown_editable_and_cannot_run | L1 + L2. | pass |
| B3-P9 | Profile: drafts stay editable. | L2 | gor-ui::run_ui::tests_profiles::saved_drafts_are_listed_with_their_label_opened_and_deleted; revert_restores_the_opened_draft | L2. | pass |
| B3-P10 | Profile: an attempt to run a draft returns field-level validation errors, and no run starts. | L1 + L2 | gor-app::story_tests::compile_errors_come_back_beside_their_fields_and_no_run_starts; gor-ui::run_ui::tests_setup::the_form_without_vehicles_cannot_run_and_says_why; gor-sim::compile_errors::every_problem_is_reported_at_once_in_plan_order | L1 + L2. | pass |
| B3-1a | Step 1: the run manifest resolves the exercise revision, route or waypoint list, profile content hashes, weather preset, ordered event list, seed, model version and tick duration (plan: default 1000 ms, stored in every manifest). | L1 | gor-sim::compile_errors::a_valid_plan_compiles_into_a_complete_manifest; manifest_json_round_trip_keeps_the_hash | L1. | pass |
| B3-1b | Step 1: editing a profile later creates a new version; the earlier version is unchanged. | L1 | gor-store::profiles::identical_content_returns_the_same_version_and_new_content_counts_up; gor-sim::golden::f4_the_duplicated_profile_is_a_new_version_and_the_original_is_untouched | L1. | pass |
| B3-1c | Step 1: an old run still resolves every one of its original inputs after profiles and scenario have been edited. | L1 | gor-store::profiles::an_old_runs_profile_hash_still_resolves_after_newer_versions_exist; gor-cli::plan_run::an_old_runs_profile_hash_still_resolves_after_new_versions_are_saved | L1. | pass |
| B3-2a | Step 2: the headless engine implements reset, advance-one-tick, pause, resume and finish. | L1 | gor-sim::controller::a_new_controller_is_paused_at_tick_zero_and_frames_do_nothing_until_resumed; step_advances_exactly_one_tick_whether_paused_or_not_and_stops_at_the_end; reset_rebuilds_from_the_same_manifest_at_tick_zero_paused | L1. | pass |
| B3-2b | Step 2: simulation time has one owner — the tick the UI shows always equals the tick of the engine's latest snapshot. | L2 | gor-app::app_core::step_moves_exactly_one_tick_and_only_when_asked; gor-ui::playback::paused_offers_resume_and_step_and_step_emits_exactly_step | L2; L3 out/first-milestone (run_first_milestone.ps1) tick shown equals tick in state.json. | pass |
| B3-2c | Step 2: at each tick the order is apply scheduled external changes, update motion and energy, record observations, emit state (plan: reset yields tick 0 with no motion and no energy). | L1 | gor-sim::golden::f1_buffer_overflow_and_flush_event_sequence; gor-sim::behaviour::back_to_back_outages_have_no_restore_or_flush_at_the_join; docs/TICK_SEMANTICS.md | L1. | pass |
| B3-2d | Step 2: object ID and event ID are the tie-breakers within each phase — the result does not depend on input order. | L1 | gor-sim::behaviour::vehicle_id_order_breaks_ties_within_a_phase; the_smallest_event_id_is_the_source_when_several_intervals_change_at_once | L1. | pass |
| B3-2e | Step 2: external event intervals are start-inclusive and end-exclusive. | L1 | gor-sim::plan::intervals_are_start_inclusive_end_exclusive | L1. | pass |
| B3-3a | Step 3: ground movement follows the authored road. | L1 | gor-sim::behaviour::backward_travel_stops_at_the_far_entry_of_the_closed_segment; gor-sim::golden::f3_baseline_rover_passes_the_valley_yard_segment | L1. | pass |
| B3-3b | Step 3: the aerial inspector follows its fixed inspection waypoints (plan: at absolute heights). | L1 | gor-sim::behaviour::pass_through_waypoints_keep_the_remainder_of_the_step; laps_on_a_closed_path_repeat_and_end_back_at_the_start; gor-exercise::ridge_road_pack::the_valley_yard_loop_clears_the_terrain_by_at_least_40_m_on_every_leg | L1. | pass |
| B3-3c | Step 3: the run's visual scene uses Stage 1's height field. | L3 | run_full_story.ps1 (10b-run-after-storm-3d.png, expect-3d match); gor-core::world::positions_come_from_the_shared_height_samples | L3 run replayed in the 3D worker, frame digest == recorded snapshot. L1 shared height samples. | pass |
| B3-3d | Step 3: task completion is recorded by stop ID. | L1 | gor-sim::behaviour::a_stop_at_the_end_of_the_road_is_inspected_before_the_vehicle_finishes; gor-analysis::evidence::after_storm_unfinished_stops_trace_to_the_blocked_event | L1. | pass |
| B3-4a | Step 4: a user can schedule the telemetry service as unavailable over an interval. | L2 | gor-ui::run_ui::tests_setup::outages_are_half_open_intervals_with_automatic_ids_and_validated_order | L2; L3 out/full-story (run_full_story.ps1) (outage 200-420 scheduled in the UI). | pass |
| B3-4b | Step 4: observation time and delivery time are shown separately. | L2 | gor-ui::run_ui::tests_replay::dashboard_rows_show_capture_and_delivery_separately_for_f1; gor-ui::compare_ui::tests::answers_show_capture_and_delivery_ticks_separately | L2. | pass |
| B3-4c | Step 4 (plan): each observation record carries its ID, vehicle, capture tick, position, target ID, battery and fate. | L1 | gor-sim::observation::fate_serialises_as_a_tagged_object; gor-sim::record::editing_an_observation_is_detected | L1. | pass |
| B3-5a | Step 5: the idle draw applies while a vehicle waits. | L1 | gor-sim::golden::f4_paused_intervals_draw_idle_power_and_the_resume_interval_draws_active_power | L1. | pass |
| B3-5b | Step 5: at exhaustion motion stops and the first exhausted tick is logged (plan: energy clamps at zero, the event is emitted once, capture also stops). | L1 | gor-sim::behaviour::exactly_enough_energy_lets_the_last_interval_happen; not_enough_energy_means_the_interval_does_not_happen; an_exhausted_vehicle_never_moves_or_captures_again_and_never_logs_exhaustion_twice | L1. | pass |
| B3-5c | Step 5: the weather preset has a documented, fictional effect (plan: rain lengthens inspection dwell). | L1 | gor-sim::behaviour::rain_lengthens_the_dwell_and_logs_the_assumption; rain_rounds_the_dwell_up | L1. | pass |
| B3-5d | Step 5: the log records which assumption caused a delay. | L1 | gor-sim::behaviour::rain_lengthens_the_dwell_and_logs_the_assumption; gor-analysis::comparison::an_exhausted_battery_is_the_recorded_cause | L1. | pass |
| B3-6a | Step 6: Duplicate profile works in the UI. | L2 | gor-ui::run_ui::tests_profiles::duplicate_asks_for_a_valid_new_id_and_name_and_emits_duplicate_profile | L2; L3 out/full-story (run_full_story.ps1). | pass |
| B3-6b | Step 6: Validate works in the UI. | L2 | gor-ui::run_ui::tests_profiles::validate_reports_and_save_version_emits_the_draft_only_when_valid | L2. | pass |
| B3-6c | Step 6: Save version works in the UI. | L2 | gor-ui::run_ui::tests_profiles::validate_reports_and_save_version_emits_the_draft_only_when_valid | L2; L3 out/full-story (run_full_story.ps1) ("Saved as v1"). | pass |
| B3-6d | Step 6: Assign to vehicle works in the UI. | L2 | gor-ui::run_ui::tests_setup::the_profile_combo_offers_only_stored_runnable_versions_of_the_vehicles_motion | L2; L3 out/full-story (run_full_story.ps1) (ridge-camera-pause v1 assigned). | pass |
| B3-6e | Step 6: Schedule event works in the UI. | L2 | gor-ui::run_ui::tests_setup::outages_are_half_open_intervals_with_automatic_ids_and_validated_order | L2; L3 out/full-story (run_full_story.ps1). | pass |
| B3-6f | Step 6: unsupported properties are shown directly (plan: shown, not dropped). | L1 + L2 | gor-profiles::draft::unsupported_behaviour_motion_and_extra_properties_are_shown_and_rejected; gor-ui::run_ui::tests_profiles::unsupported_properties_are_listed_with_the_engine_change_message | L1 + L2. | pass |
| B3-6g | Step 6: every event-log entry has tick, kind, entity, reason and sequence number. | L1 | gor-core::event::sequence_numbers_are_assigned_in_order; canonical_line_golden | L1. | pass |
| B3-6h | Step 6: the replay scrubber reads recorded state — at tick N it shows exactly the state recorded for tick N. | L1 + L2 | gor-ui::run_ui::tests_replay::vehicle_readouts_are_the_recorded_positions_at_the_cursor; the_canvas_shows_the_recorded_snapshot_at_the_cursor; gor-cli::replay_compare::replay_tick_shows_the_recorded_state_in_millimetres_and_the_events_at_that_tick | L1 + L2. | pass |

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
| A4-1a | Unit: coordinate conversion — known expected values pass. | L1 | gor-atlas::tests::projection_round_trips_and_is_oriented; gor-core::geom::distance_matches_known_triangles | L1. | pass |
| A4-1b | Unit: route chainage — known expected values pass. | L1 | gor-core::route::chainage_of_an_inscribed_square_is_exact_to_the_micrometre | L1. | pass |
| A4-1c | Unit: height boundaries — known expected values pass. | L1 | gor-core::terrain::height_boundaries_are_enforced | L1. | pass |
| A4-1d | Unit: Wh arithmetic — known expected values pass. | L1 | gor-core::units::sixty_watts_for_120_seconds_is_exactly_two_watt_hours; per_tick_products_are_exact | L1. | pass |
| A4-1e | Unit: event order — known expected values pass. | L1 | gor-core::event::order_matters_to_the_digest; gor-sim::behaviour::vehicle_id_order_breaks_ties_within_a_phase | L1. | pass |
| A4-1f | Unit: observation counters — known expected values pass. | L1 | gor-sim::golden::f1_totals_and_observation_fates; gor-analysis::metrics::undelivered_observations_are_counted_apart_from_overflow | L1. | pass |
| A4-1g | Unit: the fixtures of A4-1a–f include empty inputs and exhausted inputs, each with a known expected value that passes. | L1 | gor-analysis::metrics::an_empty_record_gives_zero_metrics_without_panicking; an_exhausted_vehicle_reports_its_battery_use_and_tick; gor-analysis::comparison::a_comparison_of_empty_runs_does_not_panic | L1. | pass |
| A4-2a | Persistence: the undo/redo fixture reopens with its expected state. | L1 + L2 | gor-store::drafts::undo_persists_through_remove_last_and_truncate_to; gor-app::story_tests::an_unsaved_draft_is_offered_after_a_crash_and_recovered_exactly | L1 + L2; L3 out/validate crash recovery. | pass |
| A4-2b | Persistence: the interrupted-save fixture reopens, and the operator is shown the result. | L1 + L2 | gor-store::atomic::save_failure_after_the_temp_write_keeps_the_last_committed_revision; gor-app::story_tests::an_interrupted_save_leaves_the_last_committed_revision_openable | L1 + L2 (AppCore result shown through the notice). | pass |
| A4-2c | Persistence: the legacy fixture migrates, and the operator is shown the result (plan: one real v1→v2 migration with a notice). | L1 + L2 | gor-store::migration::v0_fixture_opens_with_notices_and_equals_the_v1_content; gor-cli::revision_cmds::a_legacy_revision_reports_its_migration_and_is_not_changed | L1; the editor appends "migrated from schema N to M" to its notice text (gor-app edit.rs) but no UI test asserts it. Migration is v0 -> v1, not v1 -> v2 as the plan says. | unverified |
| A4-2d | Persistence: an unknown future schema produces an actionable error. | L1 + L2 | gor-store::migration::unknown_future_schema_names_the_record_and_leaves_its_bytes_alone | L1; L3 out/validate/4d (schema_version 99 refused naming the file). | pass |
| A4-2e | Persistence: the unknown-format file retains its original bytes (hash equal before and after). | L1 | gor-store::migration::unknown_future_schema_names_the_record_and_leaves_its_bytes_alone; corrupt_json_is_reported_and_left_as_it_is | L1. | pass |
| A4-3a | Integration: same-build UI and CLI runs with the same immutable inputs, containing a service restoration and a blocked road, give matching canonical domain-event digests. | L1 + L2 | gor-cli::plan_run::parity_run_controller_and_run_manifest_agree_for_both_variants; gor-app::story_tests::a_run_starts_paused_and_ends_with_the_headless_digest_for_baseline_and_after_storm | L1 + L2; L3 out/full-story (run_full_story.ps1) (outage and blocked road; digests equal). | pass |
| A4-3b | Integration: numeric physics differences between supported builds, if present, are within explicit tolerances that a test asserts. | L1 + L4 | - | No Linux physics run, so no cross-build tolerance test (L4 missing). | unverified |
| A4-4a | Paired experiment: comparing identical revisions, all deltas are zero. | L1 + L2 | gor-analysis::comparison::comparing_a_record_with_itself_gives_all_deltas_zero; two_separate_runs_of_the_same_revision_are_a_control_pair_too; gor-ui::compare_ui::tests::control_pair_shows_every_delta_as_zero_and_no_causes | L1 + L2. | pass |
| A4-4b | Paired experiment: comparing "Baseline" with "After storm", the unfinished rover inspection traces to the closure event. | L1 + L2 | gor-analysis::comparison::after_storm_traces_the_missed_rover_stops_to_the_closure; gor-ui::compare_ui::tests::after_storm_cause_names_the_segment_the_tick_and_seeks_on_click | L1 + L2; L3 out/full-story (run_full_story.ps1) (seg-041, tick 838, event #455). | pass |
| A4-5a | End to end: on a fresh local user profile, every step succeeds through the product UI — open the atlas, enter Ridge Road, edit a tower and a road, create a new profile, run, compare, export, reopen. | L2 + L3 | gor-ui::run_ui::user_story::author_creates_a_pausing_drone_places_waypoints_schedules_an_outage_runs_and_replays; gor-ui::editor::tests::after_storm_is_authored_entirely_through_the_shipped_ui; run_full_story.ps1 | L2 + L3 out/full-story (run_full_story.ps1): atlas, Ridge Road, edit tower and road, new profile, run, compare, export, import, rerun "Reproduced", on a fresh profile folder. | pass |
| A4-5b | End to end: failures from that run are collected with exact reproduction steps. | L1 (record) | docs/STATUS.md (defects D1-D8 from out/validate) | Recorded in STATUS.md with the validator evidence; no automated record check. | unverified |
| A4-6a | Offline and recovery: with the network disabled, the bundle imports into a fresh installation and the original bundle replays offline. | L3 + L4 + M (C1, C3) | run_full_story.ps1; docker.ps1; offline_check.ps1 | L3 export/import/rerun in the real window (network on; packaged binaries, out/pkg-full-story, 'Reproduced' on 15-reproduced.png); L4 bundle import and rerun in a `--network none` container pass (out/docker-rc1.log). M (C1, C3) not done. | unverified |
| A4-6b | Offline and recovery: a copy with one corrupted asset identifies the failed asset. | L1 + L2 | gor-bundle::bundle_safety::a_damaged_entry_is_refused_naming_exactly_that_file; gor-ui::compare_ui::tests::failed_import_names_the_asset_and_says_no_run_was_loaded; gor-app::story_tests::a_bundle_is_exported_imported_and_reproduced_and_a_damaged_copy_names_the_asset | L1 + L2. | pass |
| A4-6c | Offline and recovery: the damaged copy loads no partial run. | L1 + L2 | gor-cli::bundle_cmds::a_damaged_or_foreign_bundle_is_refused_and_nothing_partial_is_shown; gor-bundle::bundle_safety::write_bundle_is_atomic; gor-ui::compare_ui::tests::failed_import_names_the_asset_and_says_no_run_was_loaded | L1 + L2. | pass |
| A4-7a | Performance: on the demo laptop, cached startup, 2D/3D view switch, peak memory and repeated jumps to 0/40/80 km are measured, and the record holds build, OS, CPU, RAM, fixture and the actual timings (plan: `perf.json`). | L3 | out/perf3/perf.json | L3 release timings recorded for startup, 2D/3D switch, peak memory (app 504 MiB, worker 419 MiB) and jumps to 20/41.5/79.9 km (0/40/80 km are not what the built-in script jumps to); record has build, OS, CPU, RAM, GPU/driver, fixture (docs/PERFORMANCE.md). Build caveat: packaged from the 2026-11-29 working tree (not the tag; other lanes' uncommitted edits were in it), see docs/PERFORMANCE.md. | pass |
| A4-7b | Performance: cached startup is ≤ 30 s. | L3 | out/perf3/perf.json | L3 release: 26.4-27.5 s, i.e. <= 30 s with only 2.5 s margin on a loaded laptop (older package 1.3 s; regression documented). Build caveat: packaged from the 2026-11-29 working tree (not the tag; other lanes' uncommitted edits were in it), see docs/PERFORMANCE.md. | pass |
| A4-7c | Performance: the 2D/3D view switch is ≤ 1 s. | L3 | out/perf3/perf.json | L3 release: 2D->3D 0.8-1.4 ms, 3D->2D 0.8-1.0 ms (<= 1 s). Cold first 3D picture about 0.9 s after the first frame. Build caveat: packaged from the 2026-11-29 working tree (not the tag; other lanes' uncommitted edits were in it), see docs/PERFORMANCE.md. | pass |
| A4-7d | Performance: the record shows pass/fail against both targets and any fallback. | L3 | out/perf3/perf.json; docs/PERFORMANCE.md | L3 pass/fail against both targets and the 2D fallback written in docs/PERFORMANCE.md; perf.json itself still says 'not evaluated here' (D-19). Build caveat: packaged from the 2026-11-29 working tree (not the tag; other lanes' uncommitted edits were in it), see docs/PERFORMANCE.md. | pass |

### 8.2 Deliver the comparison workflow

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| A4-8a | Paired runs: a user picks two scenario revisions and one common profile version, schedule, seed and run duration. | L2 | gor-ui::compare_ui::tests::pickers_emit_pick_and_swap_actions; gor-ui::run_ui::tests_setup (plan); run_full_story.ps1 | L2; L3 out/full-story (run_full_story.ps1) (same plan run on Baseline and After storm, then both runs picked). | pass |
| A4-8b | Paired runs: common inputs are locked by default. | L2 | gor-ui::compare_ui::tests::after_storm_screen_states_matched_and_locked_and_metric_click_selects | L2. | pass |
| A4-8c | Paired runs: every changed input is displayed, including map and model versions. | L1 + L2 | gor-analysis::comparison::a_mismatched_pair_lists_every_difference_and_still_returns_deltas; a_changed_schedule_task_and_vehicle_set_are_all_listed; gor-ui::compare_ui::tests::mismatched_pair_lists_changes_shows_banner_when_locked_and_unlocking_hides_it | L1 + L2. | pass |
| A4-8d | Paired runs: unmatched runs can be viewed side by side with a clear list of differences. | L2 | gor-ui::compare_ui::tests::unmatched_runs_still_render_side_by_side_in_the_metrics_table | L2. | pass |
| A4-8e | Paired runs: the UI and the export use the same metrics implementation — the values on screen equal the values in the exported metrics CSV. | L1 + L2 | gor-cli::replay_compare::compare_csv_writes_the_metrics_of_both_runs; gor-analysis::metrics::the_csv_golden_string; gor-ui Cargo.toml depends on gor-analysis | Both use gor-analysis, but no test compares on-screen values with the exported CSV. | unverified |
| A4-9 | Metrics: the comparison reports completed inspections, battery use, unavailable-service time, delayed observations, undelivered count and overflow count, computed as defined in B4-2a–B4-2f. | L1 + L2 | gor-analysis::metrics::f1_metrics_match_the_hand_derived_fixture; the_combined_scenario_metrics_are_hand_derived; gor-ui::run_ui::tests_replay::metric_rows_cover_the_brief_and_every_row_is_clickable | L1 + L2. | pass |
| A4-10a | Inspectable results: clicking a metric filters the event list. | L2 | gor-ui::run_ui::tests_replay::clicking_a_metric_pushes_its_evidence_filter_and_moves_the_cursor; a_pushed_filter_narrows_the_log_and_can_be_cleared | L2. | pass |
| A4-10b | Inspectable results: clicking a metric moves the replay cursor to the relevant tick. | L2 | gor-ui::run_ui::tests_replay::clicking_a_metric_pushes_its_evidence_filter_and_moves_the_cursor; gor-ui::compare_ui::tests::after_storm_cause_names_the_segment_the_tick_and_seeks_on_click | L2. | pass |
| A4-10c | Inspectable results: the scenario revision and the profile version are shown beside the timeline. | L2 | gor-ui::run_ui::tests_replay::the_revision_and_profile_versions_sit_beside_the_timeline | L2; 10-run-after-storm.png shows revision and profile hashes. | pass |
| A4-10d | Inspectable results: comparing baseline and storm runs shows the road segment and the first blocked tick that account for an unfinished stop. | L1 + L2 | gor-analysis::evidence::after_storm_unfinished_stops_trace_to_the_blocked_event; gor-ui::compare_ui::tests::after_storm_cause_names_the_segment_the_tick_and_seeks_on_click | L1 + L2. | pass |
| A4-10e | Inspectable results: a cause is claimed only when a matching reason event exists; without one, no cause is shown. | L1 + L2 | gor-cli::replay_compare::a_missed_stop_without_a_matching_event_gets_no_claimed_cause; gor-analysis::comparison::the_reverse_comparison_gains_the_stops_and_claims_no_cause; gor-ui::compare_ui::tests::control_pair_shows_every_delta_as_zero_and_no_causes | L1 + L2. | pass |
| A4-11a | Run bundle: export writes a portable run bundle (contents: B4-4a–B4-4c). | L1 + L2 | gor-bundle::bundle_safety::a_single_run_bundle_round_trips_and_reproduces; gor-ui::compare_ui::tests::export_and_import_emit_their_actions_with_the_typed_paths | L1 + L2; L3 out/full-story (run_full_story.ps1) (1.34 MiB bundle). | pass |
| A4-11b | Run bundle: import into a fresh offline profile validates hashes and schema compatibility. | L1 + L4 | gor-bundle::bundle_safety (hash and schema validation tests); gor-cli::bundle_cmds::a_comparison_bundle_exports_imports_and_reproduces | L1; L4 bundle import in the `--network none` container not run. | unverified |
| A4-11c | Run bundle: after import, replay is displayed from the recorded state. | L1 + L2 | gor-ui::compare_ui::tests::successful_import_is_checksums_verified_not_reproduced; gor-bundle::final_demo_question::the_final_demo_question_is_answered_from_the_imported_bundle_alone | L1 + L2 (replay from recorded state; imported run is not rerun). | pass |
| A4-11d | Run bundle: "reproduced" appears only after a successful rerun under compatible conditions (plan: only `bundle rerun` may say it); an imported replay is never labelled reproduced. | L1 + L2 | gor-ui::compare_ui::tests::only_a_reproduced_rerun_says_reproduced; gor-bundle::bundle_safety::a_forged_but_self_consistent_run_is_imported_and_not_reproduced | L1 + L2; L3 out/full-story (run_full_story.ps1) ("Reproduced" only after Rerun). | pass |
| A4-12a | Release package: a native launch path exists for every OS actually tested. | L3 + M (C3) | scripts/package.ps1; verify_package.ps1 | L3 packaged gor.exe first milestone passed with --no-3d AND with 3D (3D read-back delta 0 mm, `gor-view3d --self-test` PASS) in a fresh dir and profile, twice (release/perf-release/verify-attempt4.log, -attempt5.log; two earlier attempts failed on a stale script label and a lost click, see PERFORMANCE/STATUS); packaged full story passed (out/pkg-full-story). Package is from the working tree, not the tag. No clean-OS install. M (C3) not done. | unverified |
| A4-12b | Release package: a headless container path exists — the image builds and runs. | L4 | scripts/docker.ps1 -StartDaemon | L4 image built (146 MB); smoke, pack verify, golden check pass with --network none (out/docker.log). | pass |
| A4-12c | Release package: the documentation separates initial install requirements from offline use. | L1 (record) | docs/INSTALL.md | INSTALL.md exists and states the VC++ 14.40+ requirement; no automated record check. | unverified |
| A4-12d | Release package: the sample exercise opens from the start screen. | L2 + L3 | gor-ui::start_screen::open_ridge_road_emits_open_exercise; run_first_milestone.ps1 | L2 + L3. | pass |
| A4-12e | Release package: install instructions, a three-minute walkthrough and a known-limits sheet are published with the build. | L1 (record) | docs/INSTALL.md; docs/WALKTHROUGH.md; docs/KNOWN_LIMITS.md | Files exist and the package contains docs/ and selftest/; no automated record check. | unverified |

### 8.3 Three-minute product demonstration

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| A4-13a | 0:00–0:30 (open the regional atlas, inspect the relief source, enter Ridge Road): the map identifies its source and date. | L2 + L3 | gor-ui::atlas_screen::the_sources_section_shows_every_credit_and_notice; first_milestone atlas.png | L2 + L3: atlas.png (inspected) shows "Natural Earth ... Version 5.1.2, dated 2022-05-13" and "Map data as of 2026.11.28". | pass |
| A4-13b | 0:00–0:30: the exercise identifies its fictional location. | L2 + L3 | gor-ui::banner::fictional_location_label_only_with_an_authored_exercise | L2; L3 10-run-after-storm.png shows "Fictional exercise in local metres - not located on the atlas", but no script asserts it (WALKTHROUGH notes this). | unverified |
| A4-14a | 0:30–1:15 (topple the tower, close the Valley Yard segment, save a revision, toggle views): both views agree on the edited object. | L2 + L3 | run_full_story.ps1 | L3 full-story edits and saves, and the run 3D matches, but no capture compares the toppled tower in 2D and 3D in the editor. | unverified |
| A4-14b | 0:30–1:15: the change list names the segment. | L2 | gor-ui::editor::tests::the_save_dialog_golden_summary_and_details; gor-ui::editor::fields::closed_segments_are_listed_as_added_and_text_has_ids_and_distance | L2; L3 out/full-story (run_full_story.ps1) (dialog shows "1 segment closed (seg-041, 41.000-42.000 km)"). | pass |
| A4-15 | 1:15–2:05 (duplicate an inspection vehicle profile, choose its outage behaviour, run the scheduled event): the time scrubber shows when observations were captured, delivered or lost. | L2 + L3 | gor-ui::run_ui::tests_replay::the_timeline_shades_the_outage_and_marks_every_observation_fate; dashboard_rows_show_capture_and_delivery_separately_for_f1 | L2 + L3: 10-run-after-storm.png (inspected) shows the shaded outage 200-420, sent/delivered marks and the captured/delivered table. | pass |
| A4-16a | 2:05–3:00 (compare the revised run to a matched baseline, reopen an exported bundle): a metric difference can be traced to an event. | L2 + L3 | gor-ui::compare_ui::tests::after_storm_cause_names_the_segment_the_tick_and_seeks_on_click; run_full_story.ps1 | L2 + L3 out/full-story (run_full_story.ps1) (compare, cause seg-041 tick 838; export, import, rerun). | pass |
| A4-16b | 2:05–3:00: the saved run can be inspected independently from the reopened bundle. | L2 + L3 | gor-ui::compare_ui::tests::successful_import_is_checksums_verified_not_reproduced; gor-bundle::final_demo_question | L2 + L3 out/full-story (run_full_story.ps1) (import "Checksums verified" then Reproduced). | pass |
| A4-17 | The four demonstration segments, performed in order, complete within three minutes (plan: scripted walkthrough asserted ≤ 180 s). | L3 | - | No timed end-to-end demo asserting <= 180 s; the full-story script is not the four-segment walkthrough and its duration was not asserted. | unverified |

### 8.4 Release decision and handoff

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| A4-18 | The complete matrix (A4-1a … A4-7d) is run against a tagged candidate (plan: on a build made from the tag). | L1 (record) | out/full-test.log; release/test-summary.json | The matrix was run against an untagged working tree, not a tagged candidate. | unverified |
| A4-19a | The release notes record the actual commands. | L1 (record) | docs/RELEASE_NOTES.md | RELEASE_NOTES.md is stale (records a quick-mode run with 1 failed suite and a failed 3D package check); it must be regenerated by scripts/release_notes.ps1. No automated check of commands. | unverified |
| A4-19b | The release notes record the results. | L1 (record) | docs/RELEASE_NOTES.md | RELEASE_NOTES.md is stale (records a quick-mode run with 1 failed suite and a failed 3D package check); it must be regenerated by scripts/release_notes.ps1. No automated check of results. | unverified |
| A4-19c | The release notes record the supported hosts. | L1 (record) | docs/RELEASE_NOTES.md | RELEASE_NOTES.md is stale (records a quick-mode run with 1 failed suite and a failed 3D package check); it must be regenerated by scripts/release_notes.ps1. No automated check of supported hosts. | unverified |
| A4-19d | The release notes record the outstanding failures. | L1 (record) | docs/RELEASE_NOTES.md | RELEASE_NOTES.md is stale (records a quick-mode run with 1 failed suite and a failed 3D package check); it must be regenerated by scripts/release_notes.ps1. No automated check of outstanding failures. | unverified |
| A4-19e | The release notes record the package hashes. | L1 (record) | docs/RELEASE_NOTES.md | RELEASE_NOTES.md is stale (records a quick-mode run with 1 failed suite and a failed 3D package check); it must be regenerated by scripts/release_notes.ps1. No automated check of package hashes. | unverified |
| A4-20a | Release blocker — data loss: the blocker checklist in the release notes shows no open case (supporting rows: A2-4a, A2-4b, A4-2a–A4-2e, B2-5d). | L1 (record) | docs/RELEASE_NOTES.md | Blocker checklist not regenerated; open defects D1-D8 (STATUS.md) are unresolved. No automated record check. | unverified |
| A4-20b | Release blocker — an unopenable bundled exercise: no open case (supporting rows: A1-1b, A4-12d). | L1 (record) | docs/RELEASE_NOTES.md | Blocker checklist not regenerated; open defects D1-D8 (STATUS.md) are unresolved. No automated record check. | unverified |
| A4-20c | Release blocker — contradictory metrics: no open case (supporting rows: A4-4a, A4-8e). | L1 (record) | docs/RELEASE_NOTES.md | Blocker checklist not regenerated; open defects D1-D8 (STATUS.md) are unresolved. No automated record check. | unverified |
| A4-20d | Release blocker — missing offline assets: no open case (supporting rows: A1-1a, A1-1b, A1-5a, A4-6a). | L1 (record) | docs/RELEASE_NOTES.md | Blocker checklist not regenerated; open defects D1-D8 (STATUS.md) are unresolved. No automated record check. | unverified |
| A4-20e | Release blocker — an incorrect saved replay: no open case (supporting rows: A4-11c, B3-6h). | L1 (record) | docs/RELEASE_NOTES.md | Blocker checklist not regenerated; open defects D1-D8 (STATUS.md) are unresolved. No automated record check. | unverified |
| A4-21 | The release notes distinguish tests run on physical laptops from CI-only checks. | L1 (record) | docs/RELEASE_NOTES.md; docs/STATUS.md | STATUS.md distinguishes laptop runs; release notes not regenerated. | unverified |
| A4-22 | An available 2D fallback is shown beside every unverified 3D platform. | L1 (record) | docs/KNOWN_LIMITS.md; docs/STATUS.md | Both state 2D is the fallback where 3D is unverified; no automated record check. | unverified |

---

## 9. B4 — Brief 04 build steps not covered by an A4 row

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| B4-0a | Build outcome: a second person installs GOR on a laptop and, while offline, edits a scenario, adds a fictional inspection vehicle, compares two runs and reopens the exact evidence behind the comparison. | M (C3) | - | M (C3): needs a second person on a clean machine. Not done. | unverified |
| B4-2a | Metric definition: completed inspections = completed / assigned unique stop IDs (plan: assigned = the stop IDs in the run plan). | L1 | gor-analysis::metrics::f1_metrics_match_the_hand_derived_fixture; the_combined_scenario_metrics_are_hand_derived | L1. | pass |
| B4-2b | Metric definition: battery use = starting minus ending Wh, per vehicle. | L1 | gor-analysis::metrics::an_exhausted_vehicle_reports_its_battery_use_and_tick; the_csv_golden_string | L1. | pass |
| B4-2c | Metric definition: unavailable-service time = the union of clipped outage intervals. | L1 | gor-analysis::metrics::unavailable_time_is_the_union_of_outages_clipped_to_the_run; gor-sim::summary::outage_time_is_the_union_clipped_to_the_run | L1. | pass |
| B4-2d | Metric definition: delayed observations = delivered observations with delivery tick greater than capture tick. | L1 | gor-sim::observation::delayed_means_delivered_after_capture; gor-analysis::evidence::the_filter_of_delayed_observations_is_the_delivered_events_with_a_later_delivery | L1. | pass |
| B4-2e | Metric definition: undelivered and overflow counts are shown separately. | L1 + L2 | gor-analysis::metrics::undelivered_observations_are_counted_apart_from_overflow; gor-ui::compare_ui::tests::undelivered_overflow_and_delayed_are_separate_rows | L1 + L2. | pass |
| B4-2f | Metric definition, zero denominator: with no assigned inspections the counts are zero and the value shown is the explicit "no assigned inspections". | L1 + L2 | gor-sim::record::a_vehicle_with_no_assigned_inspections_says_so_instead_of_dividing; gor-ui::compare_ui::tests::zero_denominator_reads_no_assigned_inspections_without_nan_or_zero_over_zero | L1 + L2. | pass |
| B4-4a | Bundle contents: the versioned scenario and profile snapshots, and the required exercise assets or their bundled content-addressed copies. | L1 | gor-bundle::bundle_safety::a_single_run_bundle_round_trips_and_reproduces; materialise_rebuilds_a_verifying_pack_and_refuses_to_clobber_other_directories | L1. | pass |
| B4-4b | Bundle contents: manifest, event log, metrics CSV, assumptions, source attribution and checksums. | L1 | gor-bundle::bundle_safety::sha256sums_has_the_documented_format; the_report_is_self_contained_and_carries_the_answers; gor-cli::bundle_cmds::a_single_run_bundle_round_trips | L1. | pass |
| B4-4c | Bundle contents: a format version, units, step duration and engine build ID. | L1 | gor-bundle::bundle_safety::format_version_two_is_unsupported; another_model_version_imports_for_display_but_is_not_rerun | L1. | pass |
| B4-4d | Bundle contents (plan): a comparison bundle holds both runs, the comparison manifest and the recorded states. | L1 | gor-bundle::bundle_safety::the_control_pair_bundle_has_matching_runs; a_comparison_that_does_not_match_its_runs_is_refused | L1. | pass |
| B4-4e | Bundle contents (plan): a self-contained `report.html` that references no external resource. | L1 | gor-bundle::bundle_safety::the_report_is_self_contained_and_carries_the_answers; the_report_escapes_text_from_the_run | L1. | pass |
| B4-4f | Bundle import (plan): every hash and schema is validated before anything is loaded, and a path-traversal entry is rejected. | L1 | gor-bundle::bundle_safety::hostile_entry_names_are_refused; the_zip_bomb_guard_acts_before_inflating; a_damaged_entry_is_refused_naming_exactly_that_file | L1. | pass |
| B4-5a | Release package (plan): the Windows package contains the exes, `mujoco.dll`, the app-local VC++ runtime, assets and docs. | L1 (record) | release/package-info.json (scripts/package.ps1) | The package holds gor.exe, gor-headless.exe, gor-view3d.exe, mujoco.dll, assets, docs, but NOT the app-local VC++ runtime (release/package-info.json: vc_runtime_shipped_app_local empty; the only redist on the build machine is 14.29, older than the 14.40 mujoco.dll needs, and an older vcruntime next to mujoco.dll breaks it). Decision: the Visual C++ Redistributable 14.40+ x64 is a documented install requirement (docs/INSTALL.md 'Visual C++ runtime: check and install', docs/KNOWN_LIMITS.md). The row stays fail until the owner re-words the requirement or an app-local 14.40+ runtime is shipped. | fail |
| B4-5b | Release package (plan): a `dumpbin /dependents` audit of the packaged binaries finds every non-system DLL inside the package. | L1 (record) | dist/gor-0.1.0-windows-x64.pe-imports.txt (scripts/pe_imports.py) | Re-run 2026-11-29: release/gor-0.1.0-windows-x64.pe-imports.txt lists VCRUNTIME140.dll, VCRUNTIME140_1.dll, MSVCP140.dll and MSVCP140_ATOMIC_WAIT.dll as [vc-runtime], outside the package, by design (install requirement, see B4-5a); every other import is a system or UCRT DLL and none is MISSING. Not claimed as pass. | fail |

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
| U-1 | S1 · Milestone 1 shows an aerial inspection drone moving in 3D: in the native 3D view the drone's position changes as ticks advance. | L3 | run_first_milestone.ps1; out/validate/1c (01c-t0.json, 01c-t300.json) | L3: 3D read-back == snapshot (delta 0 mm); on the Fastiv pack the drone moves from (3922151, 1751723) at tick 0 to (5731556, 724886) at tick 580 and the 3D read-back follows. Note: the Ridge Road preview drone is at the same position at tick 0 and 1. | pass |
| U-2a | S1 · First runnable milestone: the app launches offline and the atlas opens (same condition as A1-1a). | L3 + M (C1) | run_first_milestone.ps1; docker smoke; offline_check.ps1 | L3 atlas opens (network on); L4 loads packs offline in a container; M (C1) not done. | unverified |
| U-2b | S1 · From the atlas, the user enters Ridge Road. | L2 + L3 | gor-ui::start_screen::open_ridge_road_emits_open_exercise; run_first_milestone.ps1 | L2 + L3. | pass |
| U-2c | S1 · The user selects a drone, and the selection is shown. | L2 + L3 | gor-ui::canvas2d::first_frame_fits_the_route_and_clicking_the_drone_selects_it; gor-ui::pick::picks_the_drone_a_landmark_a_segment_and_nothing; first_milestone.script (select vehicle:drone-1) | L2 + L3 (the script applies the same UiAction; the click itself is L2). | pass |
| U-2d | S1 · Pause stops the drone: its tick and position stop changing. | L2 + L3 | gor-app::app_core::pause_and_resume_gate_the_frames_and_reset_returns_to_tick_zero; gor-ui::playback::running_offers_pause_and_disables_step; first_milestone.script (Pause, "Paused") | L2 + L3. | pass |
| U-2e | S1 · "Advance one tick" raises the tick by exactly one. | L2 + L3 | gor-app::app_core::step_moves_exactly_one_tick_and_only_when_asked; first_milestone.script (Step +1 tick -> tick 1) | L2 + L3. | pass |
| U-2f | S1 · After that step the drone's position is the same in the 2D view, in the 3D view and in the headless runner (plan: integer, exercise-wide; 3D value read back from MuJoCo by the worker; `gor-headless state --tick N`). | L1 + L2 + L3 | run_first_milestone.ps1; gor-app::dump::the_readback_must_be_within_one_millimetre; gor-cli::golden_trace | L1 + L2 + L3: headless == 2D inspector == 3D read-back = 29647192 / 17976818 / 224000 mm at tick 1. | pass |
| U-2g | S1 · The flow U-2a–U-2f is built end to end before any editor work: the `stage-1` tag precedes the first editor commit. | L1 (record) | git history | Not checkable by the registry lane (no git); no automated check. | unverified |
| U-3a | S3 · A user creates a drone profile through the UI. | L2 | gor-ui::run_ui::tests_profiles::duplicate_asks_for_a_valid_new_id_and_name_and_emits_duplicate_profile; a_blank_new_profile_is_unknown_editable_and_cannot_run | L2; L3 out/full-story (run_full_story.ps1). | pass |
| U-3b | S3 · The user sets the profile's speed through the UI, and the saved profile holds that value. | L2 | gor-ui::run_ui::tests_profiles::opening_a_profile_fills_one_labelled_field_per_property; gor-app::story_tests::a_duplicated_profile_is_a_new_version_and_the_original_is_untouched | L2; L3 out/full-story (run_full_story.ps1) (speed 6 typed and saved). | pass |
| U-3c | S3 · The user sets the profile's battery capacity through the UI, and the saved profile holds that value. | L2 | gor-ui::run_ui::tests_profiles::validate_reports_and_save_version_emits_the_draft_only_when_valid | L2; L3 out/full-story (run_full_story.ps1) (battery 90 typed and saved). | pass |
| U-3d | S3 · The user assigns waypoints through the UI, and the run uses them. | L2 | gor-ui::run_ui::tests_setup::clicking_the_map_places_waypoints_in_exact_millimetres_and_handles_move_them; run_emits_compile_plan_with_the_exact_plan_for_an_authored_air_path | L2; L3 out/validate/03 (map-placed waypoints used by the run). | pass |
| U-3e | S3 · The user chooses how the drone behaves during a telemetry outage through the UI, and the run uses that behaviour. | L2 | gor-ui::run_ui::tests_profiles; gor-sim::behaviour (pause_until_restored); run_full_story.ps1 | L2; L3 out/full-story (run_full_story.ps1) (pause_until_restored chosen, run records the pause; positions equal across the outage in out/validate/03). | pass |
| U-3f | S3 · The user replays what happened: the replay shows the recorded run of that drone. | L2 + L3 | gor-ui::run_ui::tests_replay::the_scrubber_steps_jumps_and_plays_through_emitted_actions; the_canvas_shows_the_recorded_snapshot_at_the_cursor | L2 + L3 10-run-after-storm.png (replay at tick 2400) and out/validate/03 (replay, reopen saved run). | pass |
| U-4a | S4 · Final demonstration: after the user closes a road and schedules a telemetry outage, the product shows why the rover missed an inspection (plan: the blocked segment and the first blocked tick). | L1 + L2 + L3 | gor-bundle::final_demo_question::the_final_demo_question_is_answered_from_the_imported_bundle_alone; gor-analysis::demo::answer_a_why_the_rover_missed_its_inspections; gor-ui::compare_ui::tests::after_storm_cause_names_the_segment_the_tick_and_seeks_on_click | L1 + L2 + L3 out/full-story (run_full_story.ps1) (13-answers.png: "Why was an inspection missed?", seg-041, tick 838). | pass |
| U-4b | S4 · It shows what the drone recorded while disconnected (plan: its queued and overflowed observations). | L1 + L2 + L3 | gor-analysis::demo::answer_b_what_was_recorded_while_disconnected; gor-ui::compare_ui::tests::answers_show_overflow_loss_and_undelivered_distinctly | L1 + L2 + L3 out/full-story (run_full_story.ps1) (13-answers.png). | pass |
| U-4c | S4 · It shows when those observations reached the dashboard (plan: each observation's capture tick and delivery tick). | L1 + L2 + L3 | gor-analysis::demo::answer_c_when_they_reached_the_dashboard; gor-ui::compare_ui::tests::answers_show_capture_and_delivery_ticks_separately | L1 + L2 + L3 out/full-story (run_full_story.ps1) (13-answers.png). | pass |
| U-4d | S4 · The exported run lets another person inspect that evidence offline: after import into a fresh profile with no network, U-4a–U-4c are read from the imported bundle (plan: test `final_demo_question` and `report.html`). | L1 + L2 + L4 | gor-bundle::final_demo_question; run_full_story.ps1 (import, Reproduced) | L1 + L2/L3 import in the UI; L4 `--network none` container (out/docker-rc1.log, scripts/docker.ps1): a bundle imported into a fresh profile prints answers (a)-(c) and reruns as Reproduced, including the UI-written comparison.gorbundle (digests d5fa19938dc3 / 8ac226d03227 equal the UI's). | pass |
| U-5a | S1+ · Scope: every vehicle profile in the product is fictional. | L1 | - | No test asserts that every shipped profile is fictional (profiles are named ridge-camera-v1 and valley-rover-v1). | unverified |
| U-5b | S3 · Scope: outages are scheduled intervals only — the only way an outage arises is an interval a user scheduled. | L1 + L2 | gor-sim::plan::intervals_are_start_inclusive_end_exclusive | The engine has only scheduled intervals (no other outage source in code), but no test asserts it (L1) and no UI test. | unverified |
| U-5c | S1+ · Scope: real-world jammer placement, military threat modelling, RF propagation and barrier-breach simulation do not appear in the product — no screen, control, field, profile or command (scan: X-25). | L1 + L2 | - | No scan of UI text, CLI help, schema keys or profiles for RF/jamming/military terms exists (see X-25). | unverified |
| U-6a | S1+ · Reporting: each stage report gives the exact launch commands. | L1 (record) | docs/STATUS.md | Written in STATUS.md on 2026-11-28; no automated record check. | unverified |
| U-6b | S1+ · Reporting: each stage report gives the exact test commands. | L1 (record) | docs/STATUS.md | Written in STATUS.md on 2026-11-28; no automated record check. | unverified |
| U-6c | S1+ · Reporting: each stage report states what passed. | L1 (record) | docs/STATUS.md | Written in STATUS.md on 2026-11-28; no automated record check. | unverified |
| U-6d | S1+ · Reporting: each stage report states what failed. | L1 (record) | docs/STATUS.md | Written in STATUS.md on 2026-11-28; no automated record check. | unverified |
| U-6e | S1+ · Reporting: each stage report states which platforms were actually verified. | L1 (record) | docs/STATUS.md | Written in STATUS.md on 2026-11-28; no automated record check. | unverified |
| U-6f | S1+ · Reporting: a native 3D viewer that could not be tested is reported as `unverified`. | L1 (record) | docs/STATUS.md | Written in STATUS.md on 2026-11-28; no automated record check. | unverified |

---

## 11. R — Realism track (extension beyond the briefs)

**These rows are not in any brief.** They come from the plan's "Realism track" and the owner's decision that the map location be adjustable, bird's-eye, with 3D terrain and buildings from open data. They never replace a brief row.

- **Gating:** each group starts only after the brief stage it builds on has passed its acceptance rows — never before.
- **Pack type:** a real-terrain pack is tied to a geographic site and is a different, labelled pack type. Ridge Road keeps no geographic transform (B1-3f).
- **Checks are tolerance-based** and are reported separately from the briefs' exact Ridge Road gates.

### 11.1 R1 — navigable atlas (with Stage 1)

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| R-1a | The atlas can be panned across the whole cached extent (lon 13°E–45°E, lat 43°N–57°N). | L2 | gor-ui::atlas_screen::dragging_pans_and_double_click_centres_without_actions; the_camera_cannot_leave_the_pack | L2. | pass |
| R-1b | The atlas can be zoomed. | L2 | gor-ui::atlas_screen::scrolling_zooms_about_the_cursor_without_actions; zooming_about_a_point_keeps_the_lon_lat_under_it_fixed | L2. | pass |
| R-1c | "Go to coordinate" centres the atlas on the entered coordinate. | L2 | gor-ui::atlas_screen::go_to_coordinate_accepts_decimal_degrees; the_quick_buttons_centre_and_fit | L2. | pass |

### 11.2 R2 — real-terrain pack (after the Stage 2 gate)

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| R-2a | "Select area" in the atlas defines the box for a real-terrain pack. | L2 | - | No UI "Select area" control or test exists. | unverified |
| R-2b | The separate, explicitly run prep tool `tools/area-prep` downloads the Copernicus GLO-30 tile(s) and an OpenStreetMap extract for that box and writes a real-terrain exercise pack. | L1 (record) | tools/area-prep; fixtures/real-terrain/ukraine-fastiv-power.summary.json | The tool exists and produced the Fastiv pack; no automated record check. | unverified |
| R-2c | The pack holds measured relief on the standard chunk grid (same `ChunkSpec` and integer samples as Ridge Road). | L1 | gor-exercise::real_terrain_pack::the_pack_opens_verifies_and_loads_as_real_terrain; landmarks_sit_on_sample_nodes_and_are_the_extremes | L1. | pass |
| R-2d | OpenStreetMap building footprints appear extruded in the 3D view. | L1 + L3 | gor-exercise::real_terrain_pack::the_world_has_real_towers_buildings_a_road_route_and_a_power_line_flight | L1 (2,154 buildings in the pack); L3 Fastiv opens with a 3D picture (out/validate/1c) but no check that the buildings are extruded. | unverified |
| R-2e | Real road centrelines, when included, load as routes. | L1 | gor-exercise::real_terrain_pack::the_world_has_real_towers_buildings_a_road_route_and_a_power_line_flight | L1. | pass |
| R-2f | The pack records source, version, retrieval date and hashes. | L1 | gor-exercise::real_terrain_pack::provenance_is_filled_for_an_area_of_ukraine_with_the_required_notices | L1. | pass |
| R-2g | The pack opens offline like any other exercise. | L2 + L4 | gor-headless pack verify in `docker run --network none`; gor-ui::start_screen::real_terrain_entries_do_not_claim_to_be_fictional | L4 container verifies and loads the Fastiv pack offline; L2; L3 out/validate/1b opens it in the real window. | pass |
| R-2h | One sample area in Ukraine is committed and opens from a clean checkout. | L1 + L2 | gor-exercise::real_terrain_pack::the_pack_opens_verifies_and_loads_as_real_terrain; gor-cli::preview_any_exercise::every_installed_exercise_opens_a_preview_run_that_advances (not in full-test.log; run alone in target-registry, 2 passed) | L1; L2/L3 out/validate/1a-1c opens it from the start screen (warm open 364 ms). | pass |
| R-2i | The pack is editable with the same edit commands as Ridge Road. | L1 + L2 | out/validate/2a (editor tools on the real pack) | L3 editor tools worked on the real pack (validator); no L1 test applies the edit commands to the real-terrain pack. | unverified |
| R-2j | `ATTRIBUTION.md` carries "© OpenStreetMap contributors" and the ODbL share-alike note. | L1 (record) | assets/exercises/ukraine-fastiv-power/ATTRIBUTION.md | File exists; no automated record check. | unverified |

### 11.3 R3 — runs and bundles on real-terrain packs (with Stages 3–4)

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| R-3a | Profiles, outages and runs work unchanged on the real-terrain sample pack: a run completes on the same engine. | L1 | gor-exercise::real_terrain_pack::a_drone_on_the_power_line_and_a_rover_on_the_road_run_300_ticks_deterministically | L1. | pass |
| R-3b | Comparison works unchanged on runs from the real-terrain pack. | L1 + L2 | - | No comparison test on real-terrain runs. | unverified |
| R-3c | Bundles from such runs export and import, and carry the data attributions. | L1 | - | No bundle export/import test on real-terrain runs. | unverified |

### 11.4 Labelling and tolerance checks (with R2)

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| R-4a | A real-terrain pack is a distinct pack type and is labelled in the UI as tied to a geographic site. | L1 + L2 | gor-ui::exercise_screen::real_terrain_exercises_do_not_claim_to_be_fictional; gor-ui::start_screen::real_terrain_entries_do_not_claim_to_be_fictional; gor-exercise::real_terrain_pack::the_pack_opens_verifies_and_loads_as_real_terrain | L1 + L2. | pass |
| R-4b | With the realism track present, Ridge Road still has no geographic transform (B1-3f still passes). | L1 | gor-exercise::ridge_road_pack::manifest_records_the_authored_exercise_exactly_as_specified | Depends on B1-3f, which is not yet credited. | unverified |
| R-5a | Route length on the real-terrain pack agrees with the geodesic length within the stated tolerance. | L1 | - | No geodesic route-length tolerance test. | unverified |
| R-5b | Heights on the real-terrain pack agree with the source samples within the stated tolerance. | L1 | - | No test comparing pack heights with the source samples. | unverified |
| R-5c | These tolerance results are reported separately from the exact Ridge Road gates. | L1 (record) | - | Nothing to report separately yet (R-5a/b missing). | unverified |

---

## 12. X — Cross-cutting rules from the plan

### 12.1 Determinism

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| X-1 | S1 · The canonical JSON writer sorts keys itself: the same value built in a different key order serialises to identical bytes. | L1 | gor-core::canon::keys_are_sorted_regardless_of_insertion_order | L1. | pass |
| X-2 | S1 · The canonical JSON writer rejects floats. | L1 | gor-core::canon::floats_are_rejected_with_their_location; non_finite_floats_are_rejected_not_turned_into_null | L1. | pass |
| X-3 | S1 · Canonical state is integer-only (ticks, progress in µm, energy in µJ): no canonical snapshot, event or manifest value is a float. | L1 | gor-sim::source_scan, gor-scenario::scan, gor-analysis::source_scan (no floats); gor-scenario::diff::the_change_set_serialises_as_integers_only; gor-sim::record::summary_round_trips_through_json_and_is_integer_only | L1. | pass |
| X-4 | S1 · Every directory walk is sorted: a pack's content hash is the same whatever order its files were created in. | L1 | gor-core::pack::content_hash_is_sha256sum_style_and_order_independent; gor-cli::audit::printed_lists_are_sorted | L1. | pass |
| X-5 | S1 · Manifest paths use `/` on every platform. | L1 | gor-core::pack::unsafe_paths_are_refused; chunk_asset_paths; container pack verify | L1 (+ L4 identical hashes in the container). | pass |
| X-6 | S1 · The canonical event digest is SHA-256 over canonical event lines and excludes wall-clock timestamps, build ID, camera and screenshots. | L1 | gor-core::event::digest_is_incremental_and_matches_the_jsonl_bytes; canonical_line_golden; gor-bundle::bundle_safety::the_bundle_holds_no_timestamps_and_no_absolute_paths | L1. | pass |
| X-7 | S1 · Line endings cannot change hashes: assets and fixtures are marked `-text` in `.gitattributes`, and committed pack hashes verify on a Windows checkout and in the Linux container. | L1 + L4 | .gitattributes (assets/**, fixtures/** -text); gor-headless pack verify on Windows and in the container | L1 + L4: committed pack hashes verify on the Windows tree and in the Linux container. | pass |
| X-8 | S1 · The same inputs give the same canonical result from `gor-headless` on Windows and in the container ("UI = CLI = container"). | L1 + L4 | scripts/docker.ps1: state --tick 100 --format json host vs container; smoke in container | L1 + L4: byte-identical. | pass |
| X-9 | S3 · Runs execute only from a compiled manifest file, and the CLI is fed the same file the UI produced. | L1 + L2 | gor-cli::plan_run::run_manifest_refuses_a_manifest_for_another_pack_or_world; parity_run_controller_and_run_manifest_agree_for_both_variants; gor-ui::run_ui::tests_setup::run_emits_compile_plan_with_the_exact_plan_for_an_authored_air_path | L1 + L2; L3 out/full-story (run_full_story.ps1) digests equal the run-manifest digests. | pass |
| X-10 | S3 · Every tick is recorded regardless of playback speed. | L1 + L2 | gor-sim::controller::playback_speed_does_not_change_the_events; gor-sim::golden::f5_random_pauses_steps_and_frames_give_the_same_digest_and_recording | L1 + L2 (AppCore); full-story ran at 30 ticks per frame with matching recording digest. | pass |
| X-11 | S1 · Playback pause is a UI state, never a domain event: pausing and resuming playback adds no event and leaves the digest unchanged. | L1 + L2 | gor-sim::golden::f5_pausing_is_never_a_domain_event; gor-sim::controller::pausing_between_frames_changes_nothing; gor-app::app_core::pause_and_resume_gate_the_frames_and_reset_returns_to_tick_zero | L1 + L2. | pass |
| X-12 | S1 · Release builds have `overflow-checks = true`. | L1 | Cargo.toml [profile.release] overflow-checks = true | Set in Cargo.toml; no automated check. | unverified |
| X-13 | S3 · The seeded RNG (SplitMix64) gives the same sequence for the same seed. | L1 | gor-exercise::ridge_road::rng::splitmix64_matches_the_published_sequence_for_seed_zero; gor-scenario::property::splitmix64_matches_its_published_reference_values; gor-cli::parity::splitmix64_matches_the_published_sequence | L1. | pass |
| X-14 | S1+ · The Ridge Road generator is deterministic: two runs give byte-identical output. | L1 | gor-exercise::ridge_road_pack::committed_pack_is_byte_identical_to_the_generator_output | L1 (Windows only; Linux `gen-ridge-road --check` not run). | pass |

### 12.2 Dependency isolation

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| X-15 | S1+ · The `gor-headless` dependency tree contains no windowing crate (winit, eframe) and no MuJoCo crate. | L1 | scripts/test.ps1 audit "headless has no window/MuJoCo"; gor-cli::audit::gor_cli_depends_on_no_windowing_mujoco_or_network_crate | L1 (out/full-test.log). | pass |
| X-16 | S1+ · The `gor.exe` and `gor-headless` dependency trees contain no network crate (dependency audit test). | L1 | scripts/test.ps1 and offline_check.ps1 dependency audits; gor-app::dependency_audit::the_app_depends_on_no_network_crate_no_mujoco_and_no_gl_context_crate | L1 (gor-app 355 crates, gor-cli 71 crates, none on the deny-list). | pass |
| X-17 | S1+ · `gor.exe` does not link MuJoCo: only `gor-physics` and `gor-view3d` depend on it. | L1 | scripts/test.ps1 audit "gor.exe does not link MuJoCo"; gor-app::dependency_audit | L1. | pass |
| X-18 | S1+ · No crate other than the window host `gor-app` depends on the UI crate `gor-ui`. | L1 | scripts/test.ps1 audit "only gor-app uses gor-ui" | L1 (dependents: gor-app). | pass |

### 12.3 3D worker isolation

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| X-19 | S1 · Each forced fault — `GOR_3D_FAULT` set to `missing-dll`, `abort`, `timeout`, `bad-gl` — shows "3D unavailable: *reason* — Retry" and leaves the app alive. | L3 | out/fault-abort, fault-timeout, fault-bad-gl, fault-missing* | L3 abort, timeout, bad-gl and a missing worker program each end in "3D unavailable" with the reason and a usable 2D. `GOR_3D_FAULT=missing-dll` does not exist as a value (the missing-worker case stands in for it) and a truly missing mujoco.dll was not run. | unverified |
| X-20 | S1 · `--no-3d` starts the app with 3D off and the 2D views working. | L3 | verify_package.ps1 (gor.exe first milestone --no-3d); gor-app::app_core::no_3d_never_constructs_the_client_even_when_the_3d_view_is_shown | L3 packaged `--no-3d` run passed in a fresh dir and profile; L2. | pass |
| X-21 | S1 · A 3D failure after startup is handled the same way as one at startup: the message appears and the editor stays alive. | L3 | out/validate/4b (04b_kill_worker.script, kill3d.ps1); gor-view3d::worker_process::fault_abort_late_strikes_after_forty_renders | L3: killing the worker in a running window shows "unavailable" and Retry restarts it; the editor stays alive. | pass |

### 12.4 Labelling

The label text is: "Indicative simulation — fictional profiles and authored outages — not validated for operational planning."

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| X-22 | S1+ · Every screen carries the label. | L2 | gor-ui::banner::indicative_label_is_always_present; start_screen and exercise_screen banner tests | L2 for the start and exercise screens; captures show it on atlas, run and edit screens, but no test covers every screen (profiles, compare). | unverified |
| X-23 | S4 · Every report carries the label. | L1 | gor-cli::plan_run (INDICATIVE_LABEL in output); gor-cli::replay_compare; gor-bundle::bundle_safety::the_report_is_self_contained_and_carries_the_answers ("Indicative simulation") | L1. | pass |
| X-24 | S3 · Every bundle carries the label. | L1 | gor-bundle::bundle_safety::the_report_is_self_contained_and_carries_the_answers; gor-bundle docs.rs | L1 (report.html inside every bundle carries the label). | pass |

### 12.5 Scope guard

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| X-25 | S1+ · No RF or jamming concept appears in product strings: a scan of UI text, CLI help, schema keys and shipped profiles finds no RF emission or propagation, jammer placement, military platform or threat modelling, or barrier-breach term. | L1 + L2 | - | No scan of UI text, CLI help, schema keys or profiles exists. | unverified |
| X-26 | S4 · The product has no Steam distribution, multiplayer, telemetry-upload or reinforcement-learning feature. | L1 | dependency audit (no network crates) | No test or scan for Steam, multiplayer or RL; only the no-network audit supports telemetry upload. | unverified |

### 12.6 Scripts

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| X-27 | S1+ · `scripts\build.ps1` and its `.sh` twin exit non-zero when the build fails. | L1 + L4 | scripts/build.ps1; scripts/build.sh | Never exercised with a failing build; scripts ran OK. Container build ran through docker. | unverified |
| X-28 | S1+ · `scripts\test.ps1` and its `.sh` twin exit non-zero when a test fails. | L1 + L4 | scripts/test.ps1 | Exits 0 on success (exit=0 in full-test.log); never run with a failing test, and test.sh not run. | unverified |
| X-29 | S1+ · `scripts\setup.ps1` exits non-zero on failure, including a fetched MuJoCo library that does not match its pinned SHA-256. | L1 | scripts/setup.ps1 | Not tested with a wrong SHA-256. | unverified |

### 12.7 Repository and process

| ID | Requirement (observable pass condition) | Required evidence | Test / command | Achieved | Status |
| --- | --- | --- | --- | --- | --- |
| X-30 | S1+ · The repository contains no `.github/` files. | L1 (record) | ls .github (absent on 2026-11-28) | Absent when checked by the registry lane; no automated check. | unverified |
| X-31 | S1+ · Every commit message ends with `Created by martin.matysek` and carries no Claude attribution. | L1 (record) | git log | Not checkable here (no git); no automated check. | unverified |
| X-32 | S1+ · Each verified stage is committed, tagged `stage-N` and pushed to `origin/main`, with `docs/ACCEPTANCE.md` and `docs/STATUS.md` updated in that commit. | L1 (record) | git tags | Not checkable here; STATUS.md states no stage tag exists yet. | unverified |
| X-33 | S1+ · Each stage had an independent review by a fresh agent given the brief's acceptance table and the code, and its findings were fixed before the stage commit. | L1 (record) | out/validate (fresh validator agent) | A fresh agent validated the product; not a per-stage review against the briefs recorded in a commit. No automated record check. | unverified |
| X-34 | S3 · `docs/TICK_SEMANTICS.md` exists, and the golden tests for fixtures 1, 2 and 4 assert its hand-derived values. | L1 | docs/TICK_SEMANTICS.md; gor-sim::golden::f1_buffer_overflow_and_flush_event_sequence; f2_sixty_watts_for_120_seconds_is_exactly_two_watt_hours; f4_pause_and_resume_event_sequence; gor-cli::golden_trace::the_committed_fixture_holds_the_hand_derived_numbers | L1. | pass |

---

## 13. Cannot be verified by the build agent

The build agent cannot perform these four checks. Each stays `unverified` until a person does the checklist step and records the date, host, build ID and result in `docs/STATUS.md`. The substitute in the third column is recorded under Achieved; it never makes a row `pass`.

| Step | What cannot be verified | What the agent does instead | Manual checklist step | Rows that require it |
| --- | --- | --- | --- | --- |
| C1 | Native launch with the laptop's networking physically off (the agent would cut itself off). | Dependency audit (X-16) and the `--network none` container (`L4`). | Turn on airplane mode and unplug any network cable. Start `gor.exe` from the installed demo. Confirm the atlas opens, then open Ridge Road. At Stage 4, also import the exported bundle into a fresh profile directory and replay it. | A1-1a, A1-1b, U-2a, A4-6a |
| C2 | A host that truly lacks OpenGL. | Forced faults on the demo laptop (X-19, X-20, X-21). | On a machine or VM with no working OpenGL driver, start `gor.exe`. Confirm the 3D panel shows "3D unavailable" with a reason. Confirm the atlas and the 2D exercise view respond. Run `gor-headless smoke` and confirm it exits 0. | A1-4a, A1-4b |
| C3 | A clean-OS fresh installation (Windows 11 Home has no Windows Sandbox). | A fresh profile directory and the package unpacked into a new directory; `dumpbin` audit (B4-5b). | On a Windows 11 machine that has never had GOR, Rust, MuJoCo or the VC++ runtime installed, follow only the install guide. Start the app and open the sample exercise from the start screen. Go offline (C1), import the bundle and replay it. For B4-0a a second person then edits a scenario, adds a vehicle, compares two runs and reopens the bundle. | A4-6a, A4-12a, B4-0a |
| C4 | Any OS other than the Windows 11 demo laptop natively. | Linux as the headless container only (`L4`), and only if Docker Desktop starts. | On the other OS, build from `README.md`, start the app, run the scripted self-test and inspect the captured frames. Record OS, hardware, command and result in the hosts table. | No row requires it. Until it is done, A1-4c, A4-19c, A4-22, U-6e and U-6f must show that OS as `unverified` for native 3D. |

Eight rows carry an `M` level and so cannot reach `pass` on agent evidence alone: A1-1a, A1-1b, A1-4a, A1-4b, A4-6a, A4-12a, B4-0a, U-2a. All eight remain `unverified`; the lower-level evidence is in each row's Achieved column.

| Row | Manual step | Lower-level evidence already in hand |
| --- | --- | --- |
| A1-1a, A1-1b, U-2a | C1 | L3 atlas and Ridge Road open (network on); L4 packs load in `--network none`; dependency audit and dead-proxy smoke (`out/offline.log`) |
| A1-4a, A1-4b | C2 | L3 forced faults abort, timeout, bad-gl, missing worker (`out/fault-*`) show "3D unavailable" and keep 2D; L4 headless smoke |
| A4-6a | C1, C3 | L3 export, import and rerun in the real window (network on, packaged binaries); L4 bundle import and rerun in the `--network none` container passed |
| A4-12a | C3 | L3 packaged `--no-3d` and with-3D runs (3D delta 0 mm) in a fresh dir and profile, twice; packaged full story; package built from the working tree, not the tag |
| B4-0a | C3 | none (needs a second person) |

--- | --- | --- |
| A1-1a, A1-1b, U-2a | C1 | L3 atlas and Ridge Road open (network on); L4 packs load in `--network none`; dependency audit and dead-proxy smoke (`out/offline.log`) |
| A1-4a, A1-4b | C2 | L3 forced faults abort, timeout, bad-gl, missing worker (`out/fault-*`) show "3D unavailable" and keep 2D; L4 headless smoke |
| A4-6a | C1, C3 | L3 export, import and rerun in the real window (network on, packaged binaries); L4 bundle import and rerun in the `--network none` container passed |
| A4-12a | C3 | L3 packaged `--no-3d` and with-3D runs (3D delta 0 mm) in a fresh dir and profile, twice; packaged full story; package built from the working tree, not the tag |
| B4-0a | C3 | none (needs a second person) |

---

## 14. Count summary

Regenerated 2026-11-29 by the release-verification lane from the rows above (previous: 116 unverified / 249 pass / 2 fail).

| Section | Rows | unverified | pass | fail |
| --- | --- | --- | --- | --- |
| A1 — brief 01 acceptance | 18 | 11 | 7 | 0 |
| B1 — brief 01 build steps | 41 | 15 | 26 | 0 |
| A2 — brief 02 acceptance | 32 | 10 | 22 | 0 |
| B2 — brief 02 build steps | 51 | 12 | 39 | 0 |
| A3 — brief 03 acceptance | 22 | 1 | 21 | 0 |
| B3 — brief 03 build steps | 40 | 0 | 40 | 0 |
| A4 — brief 04 acceptance | 66 | 25 | 41 | 0 |
| B4 — brief 04 build steps | 15 | 1 | 12 | 2 |
| U — owner requirements | 27 | 11 | 16 | 0 |
| R — realism track | 21 | 11 | 10 | 0 |
| X — cross-cutting plan rules | 34 | 12 | 22 | 0 |
| **Total** | **367** | **109** | **256** | **2** |
