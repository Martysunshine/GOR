//! The scope banner: what every screen must say about the results it shows.
//!
//! * Every screen carries [`gor_core::INDICATIVE_LABEL`] (requirement LEG-003,
//!   decision D-23): results are indicative, not validated.
//! * A screen with an **authored** (non-geographic) exercise open also carries
//!   [`gor_core::FICTIONAL_LOCATION_LABEL`], because local metres are not a
//!   place on the atlas.

use crate::theme;
use egui::{Frame, Margin, RichText, Ui};
use gor_core::world::{ExerciseKind, World};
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

/// The place a real-terrain exercise is about, from its manifest title: the title without a
/// trailing parenthetical (`"Fastiv power line (Ukraine, real terrain)"` -> `"Fastiv power line"`).
pub fn place_of(title: &str) -> String {
    let t = title.trim();
    let t = t.find(" (").map_or(t, |i| &t[..i]);
    t.trim().to_string()
}

/// The banner line of a real-terrain exercise: it is a real place, not a fictional one.
pub fn real_terrain_line(title: &str) -> String {
    format!("Real terrain and real OpenStreetMap infrastructure near {}, Ukraine - not a fictional exercise", place_of(title))
}

/// The exact banner lines for the exercise open in `world`.
pub fn world_lines(world: &World) -> Vec<String> {
    match world.kind {
        ExerciseKind::Authored => BannerScope::AuthoredExercise.lines().iter().map(|l| (*l).to_string()).collect(),
        ExerciseKind::RealTerrain => vec![real_terrain_line(&world.title), INDICATIVE_LABEL.to_string()],
    }
}

/// The banner of the screen of an open exercise: authored exercises carry the fictional-location
/// label, real-terrain packs say what they are instead.
pub fn world_banner(ui: &mut Ui, world: &World) {
    draw(ui, &world_lines(world));
}

/// Draw the banner in the space `ui` has left (put it in a panel).
pub fn banner(ui: &mut Ui, scope: BannerScope) {
    let lines: Vec<String> = scope.lines().iter().map(|l| (*l).to_string()).collect();
    draw(ui, &lines);
}

fn draw(ui: &mut Ui, lines: &[String]) {
    Frame::new().fill(theme::BANNER_BG).inner_margin(Margin::symmetric(10, 4)).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (i, line) in lines.iter().enumerate() {
                if i > 0 {
                    ui.separator();
                }
                ui.label(RichText::new(line.as_str()).small().color(theme::BANNER_TEXT));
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
    fn a_real_terrain_pack_says_what_it_is_and_is_not_called_fictional() {
        assert_eq!(place_of("Fastiv power line (Ukraine, real terrain)"), "Fastiv power line");
        assert_eq!(place_of("Plain title"), "Plain title");
        assert_eq!(
            real_terrain_line("Fastiv power line (Ukraine, real terrain)"),
            "Real terrain and real OpenStreetMap infrastructure near Fastiv power line, Ukraine - not a fictional exercise"
        );
        let base = crate::test_support::fixture_world();
        let real = World::from_parts(
            base.exercise.clone(),
            "Fastiv power line (Ukraine, real terrain)".into(),
            ExerciseKind::RealTerrain,
            base.terrain.clone(),
            gor_core::world::WorldData::default(),
        )
        .unwrap();
        let lines = world_lines(&real);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("near Fastiv power line, Ukraine - not a fictional exercise"), "{lines:?}");
        assert!(lines.iter().any(|l| l == INDICATIVE_LABEL));
        assert!(!lines.iter().any(|l| l == FICTIONAL_LOCATION_LABEL));
        assert_eq!(world_lines(&base).len(), 2);
        assert!(world_lines(&base).iter().any(|l| l == FICTIONAL_LOCATION_LABEL));
        let h = Harness::builder()
            .with_size(egui::vec2(1400.0, 60.0))
            .build_ui_state(|ui, w: &mut World| world_banner(ui, w), real);
        h.get_by_label_contains("near Fastiv power line, Ukraine - not a fictional exercise");
        h.get_by_label(INDICATIVE_LABEL);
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
