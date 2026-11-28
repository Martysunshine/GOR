//! Street-level map and the "Convert to field" flow, drawn inside the atlas screen.
//!
//! * [`data`]: the vector data of a viewport as `gor-area viewport` writes it.
//! * [`draw`]: the Google-Maps-like style (water, roads with casing, buildings, power, places).
//! * [`field`]: the field rectangle, its limits and validation messages.
//! * [`progress`]: the progress lines of `gor-area ... --progress json`.
//! * [`state`]: [`MapState`] (debounced viewport requests, select tool, convert state machine).
//! * [`select`], [`panel`]: pointer handling and the panels.
//!
//! No I/O happens here. The host drains [`MapState::take_outbox`], runs the `gor-area` tool and
//! reports results through the `MapState` methods; see `gor-app`'s `area_mode`.

pub mod data;
pub mod draw;
pub mod field;
pub mod panel;
pub mod progress;
pub mod select;
pub mod state;

pub use data::ViewportData;
pub use field::FieldRect;
pub use progress::{ProgressLine, parse_progress_line};
pub use state::{BuildRequest, Convert, HillshadeRequest, LoadStatus, MapState, Outbox, Tool, ToolFailure, ViewportRequest, Visible};
