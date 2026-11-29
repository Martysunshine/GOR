//! # gor-ui — host-agnostic egui screens
//!
//! The UI is a **pure function of state that returns actions**:
//!
//! * Screens read the authored [`gor_core::world::World`], the current
//!   [`gor_core::snapshot::WorldSnapshot`], a read-only
//!   [`playback::PlaybackStatus`] and host-supplied 3D status, and return a
//!   `Vec<`[`UiAction`]`>` describing what the host should do.
//! * Screens never own simulation time, never do I/O and never spawn
//!   processes. The desktop host (eframe) owns the engine, the 3D worker and
//!   files; it calls the screen functions every frame and applies the actions.
//! * The only state a screen mutates is *view* state ([`ViewState`]: camera,
//!   layer toggles, filter text, hover readout) and the [`ReliefCache`] of
//!   shaded-relief textures. Neither is canonical; neither can change the run.
//!
//! Because of this, every screen can be driven headlessly by `egui_kittest`
//! and the UI cannot desynchronise from the engine.
//!
//! ## Per-frame host contract
//!
//! ```ignore
//! // once, at start-up: palette, spacing and the fallback glyph for the check mark
//! gor_ui::theme::apply(ctx);
//!
//! // when an exercise or revision is opened
//! view = ViewState::default();     // `fit_pending` is true: the first frame fits the road
//! relief.clear();                  // after a terrain edit: relief.invalidate(&relief::chunks_for_samples(..))
//!
//! // every frame, inside eframe's `App::ui` (egui 0.37 hands the app a root `Ui`)
//! let actions = gor_ui::exercise_screen(ui, &world, &snapshot, &run, &mut view, &view3d, &mut relief);
//! for action in &actions {
//!     view.apply(action);          // selection + view mode: view state only
//!     host.handle(action);         // Pause/Resume/Step/Reset/SetTicksPerFrame/Pick3d/Retry3d/OpenAtlas/...
//! }
//! // The screen already asked egui for one more frame when it returned actions.
//!
//! // 3D: copy `view.orbit` and `view.selection` into the next `Scene3dRequest`, size the image
//! // from `view.view3d_size_px(ppp)`, and put the worker's answer into `View3dPanelState`
//! // (`status`, `image`, `frame`). `Pick3d` is answered with a `Select` of the `PickResult`.
//! ```
//!
//! `run` is any [`PlaybackStatus`] (a thin wrapper over the engine's run controller) and
//! `snapshot` is the engine's snapshot for the current tick.
//!
//! ## Atlas and start screens
//!
//! ```ignore
//! // when the atlas is opened (the pack is opened once by the host, read-only)
//! let mut atlas_state = AtlasState::new(&pack);   // first frame fits the region; keep it while the atlas is open
//!
//! // every frame the atlas is shown
//! for action in gor_ui::atlas_screen(ui, &pack, &mut atlas_state) {
//!     atlas_state.apply(&action);                 // optional: the screen already applied AtlasSelect
//!     host.handle(action);                        // BackToStart; AtlasSelect is informational
//! }
//! // The shaded-relief texture is built once from `Relief::shaded_rgba` by the screen itself
//! // (first frame with the relief layer on) and kept in `atlas_state`; nothing to supply.
//!
//! // every frame the start screen is shown; `exercises` is built from `list_exercises`
//! for action in gor_ui::start_screen(ui, &exercises) {
//!     host.handle(action);                        // OpenAtlas / OpenExercise(id) / Exit
//! }
//! ```
//!
//! Atlas clicks only explore the atlas (`AtlasSelect`); only the start screen emits `OpenExercise`.

#![forbid(unsafe_code)]

pub mod actions;
pub mod atlas_screen;
pub mod atlas_state;
pub mod banner;
pub mod canvas2d;
pub mod compare_ui;
pub mod editor;
pub mod exercise_screen;
pub mod format;
pub mod inspector;
pub mod map_layers;
pub mod map_ui;
pub mod objects;
pub mod pick;
pub mod playback;
pub mod relief;
pub mod run_ui;
pub mod start_screen;
pub mod theme;
pub mod view;
pub mod view3d_panel;

#[cfg(test)]
pub(crate) mod test_support;

pub use actions::UiAction;
pub use atlas_screen::atlas_screen;
pub use atlas_state::{AtlasSelection, AtlasState};
pub use exercise_screen::exercise_screen;
pub use playback::PlaybackStatus;
pub use relief::ReliefCache;
pub use start_screen::{ExerciseListEntry, ExerciseStatus, start_screen};
pub use view::{Camera2d, Ground3d, Layers, ViewMode, ViewState};
pub use view3d_panel::{View3dImage, View3dPanelState, View3dStatus};
