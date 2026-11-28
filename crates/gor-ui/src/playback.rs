//! Playback controls.
//!
//! The UI only *observes* the run through [`PlaybackStatus`] (implemented by
//! the host over the engine's run controller) and asks for changes with
//! [`UiAction`]s. Pausing is playback, not a domain event; the speed only
//! changes how many `advance` calls the host makes per frame
//! (see `docs/TICK_SEMANTICS.md` §1).

use crate::actions::UiAction;
use crate::format;
use egui::{Button, RichText, Ui};

/// Read-only view of the run controller.
pub trait PlaybackStatus {
    /// Current tick (`0..=duration_ticks`).
    fn tick(&self) -> u64;
    /// Run duration `D`: the run is finished after tick `D`.
    fn duration_ticks(&self) -> u64;
    /// Duration of one tick.
    fn tick_ms(&self) -> u32;
    /// Whether the user has paused playback.
    fn is_paused(&self) -> bool;
    /// Whether tick `D` has been reached.
    fn is_finished(&self) -> bool;
    /// How many ticks the host advances per frame while running.
    fn ticks_per_frame(&self) -> u32;
}

/// Speeds offered in the selector, in ticks per frame.
pub const SPEEDS: [u32; 5] = [1, 2, 5, 10, 30];

/// `"Tick 1 / 900"`.
pub fn tick_readout(p: &dyn PlaybackStatus) -> String {
    format!("Tick {} / {}", p.tick(), p.duration_ticks())
}

/// Simulated time since tick 0, `"00:00:01"`.
pub fn time_readout(p: &dyn PlaybackStatus) -> String {
    format::hms(p.tick().saturating_mul(u64::from(p.tick_ms())))
}

/// Accessible name of a speed button: `"1 tick per frame"`, `"5 ticks per frame"`.
pub fn speed_label(tpf: u32) -> String {
    if tpf == 1 { "1 tick per frame".to_string() } else { format!("{tpf} ticks per frame") }
}

/// The playback bar: Pause/Resume, Step, Reset, speed, tick and simulated time.
/// Buttons emit actions; nothing here changes the run.
pub fn playback_panel(ui: &mut Ui, playback: &dyn PlaybackStatus) -> Vec<UiAction> {
    let mut actions = Vec::new();
    let paused = playback.is_paused();
    let finished = playback.is_finished();
    ui.horizontal_wrapped(|ui| {
        // One toggle: shows what clicking it will do.
        let (label, action) = if paused || finished { ("Resume", UiAction::Resume) } else { ("Pause", UiAction::Pause) };
        if ui.add_enabled(!finished, Button::new(label).min_size(egui::vec2(72.0, 0.0))).clicked() {
            actions.push(action);
        }
        let step = ui
            .add_enabled(paused && !finished, Button::new("Step +1 tick"))
            .on_disabled_hover_text("Pause playback to step one tick at a time.");
        if step.clicked() {
            actions.push(UiAction::Step);
        }
        if ui.button("Reset").on_hover_text("Return the run to tick 0.").clicked() {
            actions.push(UiAction::Reset);
        }

        ui.separator();
        ui.label("Ticks per frame:");
        let current = playback.ticks_per_frame();
        for tpf in SPEEDS {
            let r = ui.add(Button::selectable(current == tpf, tpf.to_string())).accessible_name(speed_label(tpf));
            if r.clicked() && current != tpf {
                actions.push(UiAction::SetTicksPerFrame(tpf));
            }
        }

        ui.separator();
        ui.label(RichText::new(tick_readout(playback)).monospace());
        ui.label(RichText::new(time_readout(playback)).monospace()).on_hover_text(format!(
            "Simulated time since tick 0 ({} ms per tick)",
            playback.tick_ms()
        ));
        let state = if finished {
            RichText::new("Run finished").color(crate::theme::TEXT_WEAK)
        } else if paused {
            RichText::new("Paused").color(crate::theme::WARN)
        } else {
            RichText::new("Running").color(crate::theme::OK)
        };
        ui.label(state);
    });
    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::FakePlayback;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    struct State {
        playback: FakePlayback,
        actions: Vec<UiAction>,
    }

    fn harness(playback: FakePlayback) -> Harness<'static, State> {
        Harness::builder().with_size(egui::vec2(1200.0, 80.0)).build_ui_state(
            |ui, s: &mut State| {
                let a = playback_panel(ui, &s.playback);
                s.actions.extend(a);
            },
            State { playback, actions: Vec::new() },
        )
    }

    #[test]
    fn paused_offers_resume_and_step_and_step_emits_exactly_step() {
        let mut h = harness(FakePlayback::paused_at_1());
        assert!(h.query_by_label("Pause").is_none());
        h.get_by_label("Resume");
        h.get_by_label("Tick 1 / 900");
        h.get_by_label("00:00:01");
        h.state_mut().actions.clear();
        h.get_by_label("Step +1 tick").click();
        h.run();
        assert_eq!(h.state().actions, vec![UiAction::Step]);
    }

    #[test]
    fn running_offers_pause_and_disables_step() {
        let mut h = harness(FakePlayback::running());
        assert!(h.query_by_label("Resume").is_none());
        assert!(h.get_by_label("Step +1 tick").accesskit_node().is_disabled());
        h.get_by_label("Pause").click();
        h.run();
        assert_eq!(h.state().actions, vec![UiAction::Pause]);
        h.state_mut().actions.clear();
        // A click on the disabled Step button does nothing.
        h.get_by_label("Step +1 tick").click();
        h.run();
        assert!(h.state().actions.is_empty());
    }

    #[test]
    fn reset_resume_and_speed_emit_their_actions() {
        let mut h = harness(FakePlayback::paused_at_1());
        h.get_by_label("Reset").click();
        h.run();
        assert_eq!(h.state().actions, vec![UiAction::Reset]);
        h.state_mut().actions.clear();
        h.get_by_label("Resume").click();
        h.run();
        assert_eq!(h.state().actions, vec![UiAction::Resume]);
        h.state_mut().actions.clear();
        h.get_by_label("10 ticks per frame").click();
        h.run();
        assert_eq!(h.state().actions, vec![UiAction::SetTicksPerFrame(10)]);
    }

    #[test]
    fn finished_run_cannot_resume_or_step() {
        let mut p = FakePlayback::paused_at_1();
        p.tick = 900;
        p.finished = true;
        let h = harness(p);
        assert!(h.get_by_label("Resume").accesskit_node().is_disabled());
        assert!(h.get_by_label("Step +1 tick").accesskit_node().is_disabled());
        h.get_by_label("Run finished");
        h.get_by_label("00:15:00");
    }
}
