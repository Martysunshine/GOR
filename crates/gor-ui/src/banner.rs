//! The scope banner: what every screen must say about the results it shows.
//!
//! * Every screen carries [`gor_core::INDICATIVE_LABEL`] (requirement LEG-003,
//!   decision D-23): results are indicative, not validated.
//! * A screen with an **authored** (non-geographic) exercise open also carries
//!   [`gor_core::FICTIONAL_LOCATION_LABEL`], because local metres are not a
//!   place on the atlas.

use crate::theme;
use egui::{Frame, Margin, RichText, Ui};
use gor_core::{FICTIONAL_LOCATION_LABEL, INDICATIVE_LABEL};

/// Which texts a banner must show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BannerScope {
    /// A screen with no exercise open (start, atlas): the indicative label only.
    General,
    /// A screen showing an authored, non-geographic exercise: both labels.
    AuthoredExercise,
}

impl BannerScope {
    /// The exact lines the banner shows, in order.
    pub fn lines(self) -> &'static [&'static str] {
        match self {
            BannerScope::General => &[INDICATIVE_LABEL],
            BannerScope::AuthoredExercise => &[INDICATIVE_LABEL, FICTIONAL_LOCATION_LABEL],
        }
    }
}

/// Draw the banner in the space `ui` has left (put it in a panel).
pub fn banner(ui: &mut Ui, scope: BannerScope) {
    Frame::new().fill(theme::BANNER_BG).inner_margin(Margin::symmetric(10, 4)).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (i, line) in scope.lines().iter().enumerate() {
                if i > 0 {
                    ui.separator();
                }
                ui.label(RichText::new(*line).small().color(theme::BANNER_TEXT));
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    fn harness(scope: BannerScope) -> Harness<'static, BannerScope> {
        Harness::builder().with_size(egui::vec2(1400.0, 60.0)).build_ui_state(|ui, s: &mut BannerScope| banner(ui, *s), scope)
    }

    #[test]
    fn indicative_label_is_always_present() {
        for scope in [BannerScope::General, BannerScope::AuthoredExercise] {
            let h = harness(scope);
            h.get_by_label(INDICATIVE_LABEL);
        }
    }

    #[test]
    fn fictional_location_label_only_with_an_authored_exercise() {
        let h = harness(BannerScope::AuthoredExercise);
        h.get_by_label(FICTIONAL_LOCATION_LABEL);
        let h = harness(BannerScope::General);
        assert!(h.query_by_label(FICTIONAL_LOCATION_LABEL).is_none());
        assert_eq!(BannerScope::General.lines(), [INDICATIVE_LABEL]);
        assert_eq!(BannerScope::AuthoredExercise.lines().len(), 2);
    }
}
