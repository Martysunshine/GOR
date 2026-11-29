//! The app's side of the street-level map: it connects the atlas's `MapState` (which only asks)
//! to the `gor-area` tool (through [`AreaService`]) once per frame.
//!
//! `AppCore::pump_area` drains the map's outbox, starts or cancels jobs on the service, feeds the
//! service's events back into the map state, and rescans the exercise list when a field was built
//! (so it shows on the start screen under "Your fields"). Nothing here blocks: the service runs
//! the tool on its own threads. If the tool is missing, the map says so and the app stays up.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gor_ui::map_ui::ProgressLine;

use crate::app_core::{AppCore, exercise_entries_with_fields};
use crate::area_client::{AreaEvent, AreaService, DEFAULT_CACHE_MAX_MB, ProcessAreaService, find_area_exe};

/// How often a missing tool is looked for again (the user may have built it meanwhile).
const RECHECK: Duration = Duration::from_secs(5);

/// The client state inside `AppCore`.
#[derive(Default)]
pub struct AreaMode {
    service: Option<Box<dyn AreaService>>,
    checked_at: Option<Instant>,
    /// `--area-tool` (consulted when the real service is created).
    pub explicit_exe: Option<PathBuf>,
}

impl AreaMode {
    pub fn new() -> Self {
        Self::default()
    }

    /// Use this service instead of the real one (tests).
    pub fn set_service(&mut self, service: Box<dyn AreaService>) {
        self.service = Some(service);
        self.checked_at = None;
    }
}

impl AppCore {
    /// Per frame: run the tool for the atlas map. Returns whether the host should keep drawing at a low rate.
    pub fn pump_area(&mut self, ctx: &egui::Context) -> bool {
        let profile = self.profile_dir();
        let known: Vec<String> = self.exercises.iter().map(|e| e.id.to_string()).collect();
        let Some(atlas) = self.atlas.as_mut() else { return false };
        let mode = &mut self.area;
        if mode.service.is_none() {
            let exe = find_area_exe(mode.explicit_exe.as_deref().or(self.config.area_tool.as_deref()));
            let mut svc = ProcessAreaService::new(exe, &profile, DEFAULT_CACHE_MAX_MB);
            let c = ctx.clone();
            svc.set_repaint(std::sync::Arc::new(move || c.request_repaint()));
            mode.service = Some(Box::new(svc));
        }
        let svc = mode.service.as_mut().expect("just created");
        let map = &mut atlas.state.map;
        // Is the tool usable? Look once, and again every few seconds while it is not.
        let due = match mode.checked_at {
            None => true,
            Some(t) => map.tool_problem.is_some() && t.elapsed() >= RECHECK,
        };
        if due {
            mode.checked_at = Some(Instant::now());
            let was_missing = map.tool_problem.is_some() || mode.checked_at.is_none();
            let problem = svc.check().err();
            if problem.is_none() && (was_missing || !map.cache.known) {
                map.request_cache_status();
            }
            map.set_tool_problem(problem);
        }
        map.known_ids = known;

        let out = map.take_outbox();
        if map.tool_problem.is_none() {
            if out.cancel_viewport {
                svc.cancel_viewport();
            }
            if let Some(r) = &out.viewport {
                svc.start_viewport(r);
            }
            if let Some(r) = &out.hillshade {
                svc.start_hillshade(r);
            }
            if let Some(r) = &out.build {
                svc.start_build(r);
            }
            if out.cancel_build {
                svc.cancel_build();
            }
            if out.cache_status {
                svc.cache_status();
            }
            if out.clear_cache {
                svc.cache_clear();
            }
        } else if out.build.is_some() {
            let p = map.tool_problem.clone().expect("checked");
            map.build_ended_without_result(&p.message, &p.remedy);
            // A build that never started is a failure of the Running state just entered.
        }

        let mut built = false;
        for ev in svc.poll() {
            match ev {
                AreaEvent::ViewportProgress { id, done, total, detail } => map.viewport_progress(id, done, total, &detail),
                AreaEvent::ViewportDone { id, result } => map.viewport_done(id, result),
                AreaEvent::Hillshade { bbox, result } => {
                    if let Ok(img) = result {
                        map.hillshade_ready(bbox, img);
                    }
                }
                AreaEvent::Build(line) => {
                    built |= matches!(line, ProgressLine::Done { .. });
                    map.build_line(line);
                }
                AreaEvent::BuildEnded { message, remedy } => map.build_ended_without_result(&message, &remedy),
                AreaEvent::Cache { result, note } => map.cache_result(result, note.as_deref()),
            }
        }
        let busy = svc.busy();
        if built && let Ok(assets) = &self.assets {
            self.exercises = exercise_entries_with_fields(assets, &profile.join("areas"));
        }
        if busy {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        busy
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::{AppConfig, Screen};
    use crate::area_client::FakeAreaService;
    use gor_ui::map_ui::{Convert, LoadStatus, ToolFailure, ViewportRequest, Visible};
    use gor_ui::{UiAction, start_screen};
    use std::time::Instant;

    fn assets_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets")
    }

    fn core(profile: &std::path::Path) -> AppCore {
        let config = AppConfig { assets: Some(assets_dir()), profile_dir: Some(profile.to_path_buf()), no_3d: true, ..Default::default() };
        let mut c = AppCore::new(config, Box::new(|| unreachable!("--no-3d")));
        c.apply(UiAction::OpenAtlas, Instant::now());
        assert_eq!(c.screen, Screen::Atlas);
        c
    }

    fn vis(km: f64) -> Visible {
        let (lon, lat) = (36.23_f64, 49.99_f64);
        let (dlon, dlat) = (km / (111.195 * lat.to_radians().cos()), km / 111.195);
        Visible { bbox: (lon - dlon / 2.0, lat - dlat / 2.0, lon + dlon / 2.0, lat + dlat / 2.0), width_km: km, height_km: km }
    }

    fn fake(c: &mut AppCore) -> FakeAreaService {
        let f = FakeAreaService::default();
        c.area.set_service(Box::new(f.clone()));
        f
    }

    #[test]
    fn a_street_view_makes_the_app_start_one_viewport_job() {
        let tmp = tempfile::tempdir().unwrap();
        let mut c = core(tmp.path());
        let f = fake(&mut c);
        let ctx = egui::Context::default();
        let v = vis(8.0);
        let map = &mut c.atlas.as_mut().unwrap().state.map;
        map.update_view(0.0, &v);
        map.update_view(0.5, &v);
        c.pump_area(&ctx);
        assert_eq!(f.state().viewports.len(), 1);
        assert!(matches!(c.atlas.as_ref().unwrap().state.map.load, LoadStatus::Loading { .. }));
        // The same view again starts nothing more.
        c.pump_area(&ctx);
        assert_eq!(f.state().viewports.len(), 1);
    }

    #[test]
    fn a_missing_tool_is_a_message_and_the_app_stays_up() {
        let tmp = tempfile::tempdir().unwrap();
        let mut c = core(tmp.path());
        let f = FakeAreaService::default();
        f.state().problem = Some(ToolFailure { message: "gor-area was not found".into(), remedy: "pass --area-tool".into(), offline: false });
        c.area.set_service(Box::new(f));
        let ctx = egui::Context::default();
        c.pump_area(&ctx);
        let map = &c.atlas.as_ref().unwrap().state.map;
        assert_eq!(map.tool_problem.as_ref().unwrap().remedy, "pass --area-tool");
        assert_eq!(c.screen, Screen::Atlas, "no error screen; the atlas keeps working");
        assert!(c.error.is_none());
    }

    #[test]
    fn the_real_service_reports_a_missing_exe_without_panicking() {
        let tmp = tempfile::tempdir().unwrap();
        let mut c = core(tmp.path());
        c.area.explicit_exe = Some(tmp.path().join("no-such-gor-area.exe"));
        let ctx = egui::Context::default();
        c.pump_area(&ctx);
        let p = c.atlas.as_ref().unwrap().state.map.tool_problem.clone().expect("a problem is reported");
        assert!(p.message.contains("gor-area") && p.message.contains("no-such-gor-area"), "{}", p.message);
        assert!(p.remedy.contains("--area-tool"));
        // A convert request with no tool fails cleanly instead of hanging in Running.
        let map = &mut c.atlas.as_mut().unwrap().state.map;
        map.select_default_at(49.99, 36.23);
        assert!(!map.open_confirm(), "Convert is refused when the tool is missing");
    }

    #[test]
    fn convert_runs_through_the_service_and_the_new_field_is_listed_and_openable() {
        let tmp = tempfile::tempdir().unwrap();
        let mut c = core(tmp.path());
        let f = fake(&mut c);
        let ctx = egui::Context::default();
        c.pump_area(&ctx); // tool check passes
        {
            let map = &mut c.atlas.as_mut().unwrap().state.map;
            map.select_default_at(49.99, 36.23);
            assert!(map.open_confirm());
            assert!(map.start_build());
        }
        c.pump_area(&ctx);
        assert_eq!(f.state().builds.len(), 1);
        let id = f.state().builds[0].id.clone();
        // The tool "builds" a pack: a copy of the bundled Fastiv pack under <profile>/areas/<id>.
        let dest = tmp.path().join("areas").join(&id);
        copy_dir(&assets_dir().join("exercises/ukraine-fastiv-power"), &dest);
        f.state().events.push(AreaEvent::Build(ProgressLine::Step { step: "dem".into(), detail: "tile".into(), done: 1, total: 1 }));
        f.state().events.push(AreaEvent::Build(ProgressLine::Done { detail: dest.display().to_string(), pack: Some(dest.display().to_string()), downloaded_bytes: None }));
        c.pump_area(&ctx);
        assert!(matches!(c.atlas.as_ref().unwrap().state.map.convert, Convert::Done { .. }));
        let entry = c.exercises.iter().find(|e| e.user_field).expect("the field is listed under Your fields");
        assert_eq!(entry.status, gor_ui::ExerciseStatus::Ok);
        // "Open this field" goes through the normal exercise path.
        let eid = entry.id.clone();
        c.apply(UiAction::OpenExercise(eid), Instant::now());
        assert_eq!(c.screen, Screen::Exercise, "{:?}", c.error.as_ref().map(|e| e.message.clone()));
        // Time did not advance by itself.
        assert_eq!(c.tick(), Some(0));
    }

    #[test]
    fn cancel_asks_the_service_to_stop_and_nothing_is_listed() {
        let tmp = tempfile::tempdir().unwrap();
        let mut c = core(tmp.path());
        let f = fake(&mut c);
        let ctx = egui::Context::default();
        c.pump_area(&ctx);
        {
            let map = &mut c.atlas.as_mut().unwrap().state.map;
            map.select_default_at(49.99, 36.23);
            map.open_confirm();
            map.start_build();
        }
        c.pump_area(&ctx);
        c.atlas.as_mut().unwrap().state.map.cancel_build();
        c.pump_area(&ctx);
        assert_eq!(f.state().build_cancels, 1);
        f.state().events.push(AreaEvent::Build(ProgressLine::Error { failed_step: "dem".into(), message: "cancelled".into(), remedy: String::new() }));
        c.pump_area(&ctx);
        assert!(matches!(c.atlas.as_ref().unwrap().state.map.convert, Convert::Cancelled { .. }));
        assert!(!c.exercises.iter().any(|e| e.user_field));
        assert!(!tmp.path().join("areas").exists() || std::fs::read_dir(tmp.path().join("areas")).unwrap().next().is_none());
    }

    #[test]
    fn cache_status_and_clear_go_through_the_service() {
        let tmp = tempfile::tempdir().unwrap();
        let mut c = core(tmp.path());
        let f = fake(&mut c);
        let ctx = egui::Context::default();
        c.pump_area(&ctx);
        assert_eq!(f.state().status_calls, 1, "the size is asked for once the tool is found");
        f.state().events.push(AreaEvent::Cache { result: Ok((300 << 20, 2048)), note: None });
        c.atlas.as_mut().unwrap().state.map.request_clear_cache();
        c.pump_area(&ctx);
        assert_eq!(f.state().clear_calls, 1);
        assert!(c.atlas.as_ref().unwrap().state.map.cache.known);
    }

    #[test]
    fn viewport_results_reach_the_map() {
        let tmp = tempfile::tempdir().unwrap();
        let mut c = core(tmp.path());
        let f = fake(&mut c);
        let ctx = egui::Context::default();
        let v = vis(8.0);
        {
            let map = &mut c.atlas.as_mut().unwrap().state.map;
            map.update_view(0.0, &v);
            map.update_view(0.5, &v);
        }
        c.pump_area(&ctx);
        let req: ViewportRequest = f.state().viewports[0].clone();
        f.state().events.push(AreaEvent::ViewportProgress { id: req.id, done: 3, total: 12, detail: "tile".into() });
        c.pump_area(&ctx);
        assert!(matches!(c.atlas.as_ref().unwrap().state.map.load, LoadStatus::Loading { done: 3, total: 12, .. }));
        f.state().events.push(AreaEvent::ViewportDone { id: req.id, result: Err(ToolFailure::from_tool("no network", "connect once")) });
        c.pump_area(&ctx);
        assert!(matches!(c.atlas.as_ref().unwrap().state.map.load, LoadStatus::Failed(ref x) if x.offline));
    }

    #[test]
    fn the_start_screen_groups_bundled_samples_and_fields() {
        let tmp = tempfile::tempdir().unwrap();
        copy_dir(&assets_dir().join("exercises/ukraine-fastiv-power"), &tmp.path().join("areas/ukraine-mine-5000n-3000e"));
        // The copy keeps the pack's own manifest id, so it clashes by id with the bundled one:
        // the listing still flags it as a user field and the grouping uses that flag.
        let c = core(tmp.path());
        let fields: Vec<_> = c.exercises.iter().filter(|e| e.user_field).collect();
        assert_eq!(fields.len(), 1);
        assert!(c.exercises.iter().any(|e| !e.user_field));
        let _ = start_screen::group_of(fields[0]);
        assert_eq!(start_screen::group_of(fields[0]), 2);
        let sample = c.exercises.iter().find(|e| !e.user_field && e.kind == gor_core::world::ExerciseKind::RealTerrain).unwrap();
        assert_eq!(start_screen::group_of(sample), 1);
        let ridge = c.exercises.iter().find(|e| e.id.as_str() == "ridge-road").unwrap();
        assert_eq!(start_screen::group_of(ridge), 0);
    }

    /// A tool whose every call blocks for 5 s (a hung process, a DNS timeout ...).
    struct SlowAreaService;
    impl AreaService for SlowAreaService {
        fn check(&mut self) -> Result<(), ToolFailure> {
            std::thread::sleep(std::time::Duration::from_secs(5));
            Ok(())
        }
        fn start_viewport(&mut self, _: &ViewportRequest) {}
        fn cancel_viewport(&mut self) {}
        fn start_hillshade(&mut self, _: &gor_ui::map_ui::HillshadeRequest) {}
        fn start_build(&mut self, _: &gor_ui::map_ui::BuildRequest) {}
        fn cancel_build(&mut self) {}
        fn cache_status(&mut self) {
            std::thread::sleep(std::time::Duration::from_secs(5));
        }
        fn cache_clear(&mut self) {}
        fn poll(&mut self) -> Vec<AreaEvent> {
            Vec::new()
        }
        fn busy(&self) -> bool {
            false
        }
    }

    /// Regression (startup): the map tool must never be touched on the start screen, so a slow
    /// tool cannot delay `AppCore::new` or the first frame.
    #[test]
    fn a_slow_map_tool_does_not_delay_startup_or_the_start_screen() {
        let tmp = tempfile::tempdir().unwrap();
        let t = Instant::now();
        let config = AppConfig { assets: Some(assets_dir()), profile_dir: Some(tmp.path().to_path_buf()), no_3d: true, ..Default::default() };
        let mut c = AppCore::new(config, Box::new(|| unreachable!("--no-3d")));
        // Pack verification is real work (debug build, parallel tests): well under the tool's 5 s.
        assert!(t.elapsed() < Duration::from_millis(3000), "AppCore::new took {:?}", t.elapsed());
        let t = Instant::now();
        c.area.set_service(Box::new(SlowAreaService));
        let ctx = egui::Context::default();
        // What the first frame does on the start screen.
        assert!(!c.pump_area(&ctx));
        assert!(t.elapsed() < Duration::from_millis(500), "start took {:?}", t.elapsed());
        assert_eq!(c.screen, Screen::Start);
        assert!(!c.exercises.is_empty(), "the start screen lists exercises immediately");
    }

    fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let dest = to.join(e.file_name());
            if e.file_type().unwrap().is_dir() {
                copy_dir(&e.path(), &dest);
            } else {
                std::fs::copy(e.path(), dest).unwrap();
            }
        }
    }
}
