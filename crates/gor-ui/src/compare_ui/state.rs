//! Actions and view state of the compare screens.

use gor_analysis::MetricId;
use gor_core::ids::{RunId, VehicleId};

/// One request from the compare screens to the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompareAction {
    PickBaseline(RunId),
    PickVariant(RunId),
    /// Exchange baseline and variant.
    Swap,
    /// The "Common inputs locked" box changed (the screen has already applied it).
    LockInputs(bool),
    /// A metric was clicked: the host applies `gor_analysis::evidence` (event filter and replay cursor).
    SelectMetric { vehicle: Option<VehicleId>, metric: MetricId },
    /// Move the replay cursor to a tick.
    SeekTick(u64),
    ExportBundle { path: String },
    ImportBundle { path: String },
    /// Rerun the imported bundle.
    RerunBundle,
    OpenReport,
    Close,
}

/// Which panel the right side of the composed screen shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CompareTab {
    #[default]
    Causes,
    Answers,
    Inspector,
    Bundle,
}

impl CompareTab {
    pub const ALL: [CompareTab; 4] = [CompareTab::Causes, CompareTab::Answers, CompareTab::Inspector, CompareTab::Bundle];

    pub fn label(self) -> &'static str {
        match self {
            CompareTab::Causes => "Causes",
            CompareTab::Answers => "Answers",
            CompareTab::Inspector => "Inspector",
            CompareTab::Bundle => "Bundle",
        }
    }
}

/// The default file name offered for an export.
pub const DEFAULT_EXPORT_NAME: &str = "comparison.gorbundle";

/// View state only. Nothing here can change a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompareUiState {
    /// The "Common inputs locked" box (default on).
    pub locked: bool,
    pub export_path: String,
    pub import_path: String,
    pub tab: CompareTab,
    /// The metric last clicked, highlighted in the table.
    pub selected_metric: Option<(Option<VehicleId>, MetricId)>,
}

impl Default for CompareUiState {
    fn default() -> Self {
        CompareUiState {
            locked: true,
            export_path: DEFAULT_EXPORT_NAME.to_string(),
            import_path: String::new(),
            tab: CompareTab::default(),
            selected_metric: None,
        }
    }
}

impl CompareUiState {
    /// Apply an action the screen returned (optional: the screens already applied their own).
    pub fn apply(&mut self, action: &CompareAction) {
        match action {
            CompareAction::LockInputs(v) => self.locked = *v,
            CompareAction::SelectMetric { vehicle, metric } => self.selected_metric = Some((vehicle.clone(), *metric)),
            _ => {}
        }
    }
}
