//! Everything a screen can ask the host to do.
//!
//! Screens return a `Vec<UiAction>` every frame. Buttons only *emit* actions;
//! they never change engine state themselves. The host applies each action:
//! view-only actions through [`crate::ViewState::apply`], the rest against the
//! engine's run controller, the 3D worker or the screen router.
//!
//! The enum is deliberately exhaustive (no `#[non_exhaustive]`): when a later
//! stage adds a variant (planned: `Edit(..)`, `Undo`, `Redo`, `SaveRevision`,
//! `OpenRevision`, `JumpToChainage`), the host's `match` stops compiling until
//! it handles it, so no action is silently dropped.

use crate::atlas_state::AtlasSelection;
use crate::view::ViewMode;
use gor_core::ids::ExerciseId;
use gor_core::snapshot::Selection;

/// One request from the UI to the host.
#[derive(Clone, Debug, PartialEq)]
pub enum UiAction {
    /// Stop advancing ticks (playback only; not a domain event).
    Pause,
    /// Continue advancing ticks.
    Resume,
    /// Advance exactly one tick (only offered while paused and not finished).
    Step,
    /// Reset the run to tick 0.
    Reset,
    /// Change how many `advance` calls the host makes per frame.
    SetTicksPerFrame(u32),
    /// Change (or clear) the selection shared by both views.
    Select(Option<Selection>),
    /// Pick in the 3D view at a normalised position of the 3D image:
    /// `0.0..=1.0` from the image's top-left corner. The host forwards it to
    /// the 3D worker and answers with a `Select` of the returned `PickResult`.
    Pick3d { norm_x: f32, norm_y: f32 },
    /// Try to (re)start the 3D worker.
    Retry3d,
    /// Switch between the 2D canvas, the 3D view and both side by side.
    SetView(ViewMode),
    /// Open the regional atlas screen.
    OpenAtlas,
    /// Return to the start screen.
    BackToStart,
    /// Open the exercise with this id (start screen only; the atlas never
    /// emits it: clicking the map only explores the atlas).
    OpenExercise(ExerciseId),
    /// Quit the application (start screen).
    Exit,
    /// The atlas selection changed (a country or a place, or cleared). The
    /// atlas screen has already applied it to its [`AtlasState`](crate::atlas_state::AtlasState);
    /// the host only needs to observe it. Never opens an exercise.
    AtlasSelect(Option<AtlasSelection>),
}

impl UiAction {
    /// Whether this action only changes view state (the host may still observe it,
    /// e.g. to forward a selection to the 3D worker).
    pub fn is_view_only(&self) -> bool {
        matches!(self, UiAction::Select(_) | UiAction::SetView(_) | UiAction::AtlasSelect(_))
    }
}
