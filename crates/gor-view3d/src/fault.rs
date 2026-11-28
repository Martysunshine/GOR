//! Failure vocabulary of the worker: startup errors, request errors and the fault-injection hooks,
//! all mapped to [`FaultReport`] (a short sentence for the user, the raw detail kept separately).

use gor_wire::FaultReport;
use gor_wire::limits::FrameSizeError;

/// Why the GL side of the worker could not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InitError {
    /// No window system / event loop (headless session, remote desktop without a display).
    WindowSystem(String),
    /// The driver offers no OpenGL configuration or refused to create a context.
    NoContext(String),
    /// A context exists but is core-profile only: MuJoCo's renderer is fixed-function.
    NotCompatibilityProfile { version: String, profile: String },
    /// A context exists but is older than MuJoCo's renderer needs (software GDI renderer, ...).
    GlTooOld { version: String },
    /// `GOR_3D_FAULT=bad-gl`.
    Injected,
    /// A panic while the GL side was starting (the wrapper panics on "no GL configs").
    Panicked(String),
}

/// Oldest OpenGL version MuJoCo's renderer works with (framebuffer objects).
pub const MIN_GL_VERSION: (u32, u32) = (3, 0);

const GL_DRIVER_SUMMARY: &str =
    "This computer's graphics driver cannot provide the OpenGL the 3D view needs";
const GL_DRIVER_REMEDY: &str = "Update the graphics driver, or keep using the 2D view";

impl InitError {
    pub fn report(&self) -> FaultReport {
        match self {
            InitError::WindowSystem(detail) => FaultReport::new(
                "The 3D worker could not open its hidden graphics window",
                detail,
                "Retry, or keep using the 2D view",
            ),
            InitError::NoContext(detail) => {
                FaultReport::new(GL_DRIVER_SUMMARY, detail, GL_DRIVER_REMEDY)
            }
            InitError::NotCompatibilityProfile { version, profile } => FaultReport::new(
                GL_DRIVER_SUMMARY,
                format!(
                    "OpenGL {version} provided a {profile} context; the 3D renderer needs the compatibility profile"
                ),
                GL_DRIVER_REMEDY,
            ),
            InitError::GlTooOld { version } => FaultReport::new(
                GL_DRIVER_SUMMARY,
                format!(
                    "OpenGL {version} is older than {}.{}",
                    MIN_GL_VERSION.0, MIN_GL_VERSION.1
                ),
                GL_DRIVER_REMEDY,
            ),
            InitError::Injected => FaultReport::new(
                GL_DRIVER_SUMMARY,
                "no usable OpenGL compatibility context (injected by GOR_3D_FAULT=bad-gl)",
                GL_DRIVER_REMEDY,
            ),
            InitError::Panicked(text) => FaultReport::new(
                "The 3D worker could not start",
                format!("renderer initialisation panicked: {text}"),
                "Retry, or keep using the 2D view",
            ),
        }
    }
}

/// Decides whether a context is usable for MuJoCo: OpenGL 3.0 or later and, where the driver can
/// say (3.2+), the compatibility profile. `profile_mask` is `GL_CONTEXT_PROFILE_MASK` (`None`
/// when the query is not available, i.e. before GL 3.2).
pub fn check_gl_capabilities(version: &str, profile_mask: Option<i32>) -> Result<(), InitError> {
    let Some((major, minor)) = parse_gl_version(version) else {
        return Err(InitError::GlTooOld {
            version: format!("'{version}' (unreadable)"),
        });
    };
    if (major, minor) < MIN_GL_VERSION {
        return Err(InitError::GlTooOld {
            version: version.to_owned(),
        });
    }
    if let Some(mask) = profile_mask {
        const CORE: i32 = 0x1;
        const COMPATIBILITY: i32 = 0x2;
        if mask & COMPATIBILITY == 0 {
            let profile = if mask & CORE != 0 {
                "core-profile"
            } else {
                "unknown-profile"
            };
            return Err(InitError::NotCompatibilityProfile {
                version: version.to_owned(),
                profile: profile.to_owned(),
            });
        }
    }
    Ok(())
}

/// `"4.6.0 - Build 31.0.101.5186"` -> `(4, 6)`.
pub fn parse_gl_version(version: &str) -> Option<(u32, u32)> {
    let digits = version.split_whitespace().next()?;
    let mut parts = digits.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor))
}

/// The ways a request can fail without ending the worker. Each becomes an `Error { fatal: false }`.
pub mod request {
    use super::*;

    pub fn frame_size(e: &FrameSizeError) -> FaultReport {
        FaultReport::new(
            "The 3D view was asked for a picture size that is too large",
            e.to_string(),
            "Make the 3D panel smaller, or keep using the 2D view",
        )
    }

    pub fn no_scene() -> FaultReport {
        FaultReport::new(
            "The 3D view has no scene yet",
            "a Render, Pick or UpdateTerrain request arrived before LoadScene",
            "Retry, or keep using the 2D view",
        )
    }

    pub fn unreadable(what: &str, e: &dyn std::fmt::Display) -> FaultReport {
        FaultReport::new(
            format!("The 3D worker could not read the {what}"),
            e.to_string(),
            "Retry; if it keeps happening, report it and keep using the 2D view",
        )
    }

    pub fn scene_build(e: &dyn std::fmt::Display) -> FaultReport {
        FaultReport::new(
            "The 3D scene for this area could not be built",
            e.to_string(),
            "Choose another area or keep using the 2D view",
        )
    }

    pub fn terrain_update(e: &dyn std::fmt::Display) -> FaultReport {
        FaultReport::new(
            "The terrain edit could not be shown in 3D",
            e.to_string(),
            "Reload the 3D view, or keep using the 2D view",
        )
    }

    pub fn render(e: &dyn std::fmt::Display) -> FaultReport {
        FaultReport::new(
            "The 3D view could not draw this frame",
            e.to_string(),
            "Retry, or keep using the 2D view",
        )
    }

    pub fn bad_camera(detail: &str) -> FaultReport {
        FaultReport::new(
            "The 3D camera position is not valid",
            detail,
            "Reset the 3D camera, or keep using the 2D view",
        )
    }

    pub fn pick_before_frame() -> FaultReport {
        FaultReport::new(
            "Nothing can be picked before the first 3D frame",
            "Pick arrived before any Render",
            "Retry after the first frame",
        )
    }

    pub fn bad_pick_coordinates(x: f64, y: f64) -> FaultReport {
        FaultReport::new(
            "The picked point is outside the 3D view",
            format!("norm_x = {x}, norm_y = {y}; both must be between 0 and 1"),
            "Click inside the 3D view",
        )
    }

    pub fn shared_memory(name: &str, e: &dyn std::fmt::Display) -> FaultReport {
        FaultReport::new(
            "The 3D worker could not open the shared frame buffer",
            format!("open '{name}': {e}"),
            "Retry; the app can fall back to sending frames through the pipe",
        )
    }

    pub fn shared_memory_missing() -> FaultReport {
        FaultReport::new(
            "The 3D worker was asked to use a shared frame buffer it does not have",
            "Render asked for shared memory but no block is attached",
            "Retry, or send frames through the pipe",
        )
    }

    pub fn shared_memory_small(need: usize, have: usize) -> FaultReport {
        FaultReport::new(
            "The shared frame buffer is too small for this picture",
            format!("the frame needs {need} bytes, the block holds {have}"),
            "Make the 3D panel smaller, or send frames through the pipe",
        )
    }

    pub fn version_mismatch(host: u32, worker: u32) -> FaultReport {
        FaultReport::new(
            "The 3D worker and the app are different versions",
            format!("the app speaks wire version {host}, the worker {worker}"),
            "Reinstall, or keep using the 2D view",
        )
    }

    pub fn protocol(detail: &str) -> FaultReport {
        FaultReport::protocol(detail)
    }

    pub fn mujoco_error(text: &str) -> FaultReport {
        FaultReport::new(
            "The 3D engine reported an error and stopped",
            format!("MuJoCo: {text}"),
            "Retry, or keep using the 2D view",
        )
    }

    pub fn panicked(info: &dyn std::fmt::Display) -> FaultReport {
        FaultReport::new(
            "The 3D worker hit an internal error",
            format!("worker panicked: {info}"),
            "Retry; if it keeps happening, report it and keep using the 2D view",
        )
    }
}

/// Test hooks selected by the `GOR_3D_FAULT` environment variable. Not for production use; they
/// exist so the app's recovery path (3D unavailable, Retry) can be exercised on any machine.
///
/// | value | what happens |
/// |---|---|
/// | `abort` | the worker answers `Hello`, then calls `abort()` (exit code `0xC0000409` on Windows) |
/// | `timeout` | the worker answers `Hello`, then never answers again (stdin close still ends it) |
/// | `bad-gl` | initialisation fails as if no OpenGL compatibility context existed (`Error`, exit 3) |
/// | `abort-late` | `abort()` on the render after the 40th |
/// | `timeout-late` | stops answering on the render after the 40th |
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FaultInjection {
    #[default]
    None,
    Abort,
    Timeout,
    BadGl,
    AbortLate,
    TimeoutLate,
}

/// `*-late` faults strike after this many `Render` requests: the realistic mid-session crash.
pub const LATE_AFTER_RENDERS: u32 = 40;

impl FaultInjection {
    /// Parses a `GOR_3D_FAULT` value. `None` (and an empty string) mean "no fault"; an unknown
    /// value is an error so a typo does not silently run a healthy worker.
    pub fn parse(value: &str) -> Result<Self, String> {
        Ok(match value.trim() {
            "" | "none" => FaultInjection::None,
            "abort" => FaultInjection::Abort,
            "timeout" => FaultInjection::Timeout,
            "bad-gl" => FaultInjection::BadGl,
            "abort-late" => FaultInjection::AbortLate,
            "timeout-late" => FaultInjection::TimeoutLate,
            other => {
                return Err(format!(
                    "unknown GOR_3D_FAULT '{other}' (use abort, timeout, bad-gl, abort-late or timeout-late)"
                ));
            }
        })
    }

    pub fn from_env() -> Result<Self, String> {
        match std::env::var("GOR_3D_FAULT") {
            Ok(v) => Self::parse(&v),
            Err(_) => Ok(FaultInjection::None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gor_wire::limits::validate_frame_size;

    #[test]
    fn gl_versions_parse() {
        assert_eq!(
            parse_gl_version("4.6.0 - Build 31.0.101.5186"),
            Some((4, 6))
        );
        assert_eq!(parse_gl_version("3.1 Mesa 24.0"), Some((3, 1)));
        assert_eq!(parse_gl_version("1.1.0"), Some((1, 1)));
        assert_eq!(parse_gl_version("2"), Some((2, 0)));
        assert_eq!(parse_gl_version(""), None);
        assert_eq!(parse_gl_version("OpenGL ES"), None);
    }

    #[test]
    fn capability_check_accepts_a_modern_compatibility_context() {
        assert_eq!(
            check_gl_capabilities("4.6.0 - Build 31.0.101.5186", Some(2)),
            Ok(())
        );
        // Both bits set is what some drivers report for a compatibility context.
        assert_eq!(check_gl_capabilities("4.6.0", Some(3)), Ok(()));
        // Before 3.2 the profile cannot be queried; a 3.0 context is fine.
        assert_eq!(check_gl_capabilities("3.0 Mesa", None), Ok(()));
    }

    #[test]
    fn capability_check_refuses_core_and_ancient_contexts() {
        let core = check_gl_capabilities("4.6.0", Some(1)).unwrap_err();
        assert!(matches!(core, InitError::NotCompatibilityProfile { .. }));
        let report = core.report();
        assert_eq!(report.summary, GL_DRIVER_SUMMARY);
        assert!(report.detail.contains("core-profile") && report.detail.contains("4.6.0"));
        assert!(report.remedy.contains("graphics driver"));

        let gdi = check_gl_capabilities("1.1.0", None).unwrap_err();
        assert!(matches!(gdi, InitError::GlTooOld { .. }));
        assert!(gdi.report().detail.contains("older than 3.0"));
        assert!(matches!(
            check_gl_capabilities("???", Some(2)),
            Err(InitError::GlTooOld { .. })
        ));
    }

    #[test]
    fn init_errors_become_short_sentences_with_the_raw_text_kept() {
        let r = InitError::WindowSystem("winit event loop: no display".into()).report();
        assert!(r.summary.contains("hidden graphics window"));
        assert_eq!(r.detail, "winit event loop: no display");
        assert!(r.unavailable_line().starts_with("3D unavailable: "));

        let r = InitError::NoContext("create OpenGL 2.0 compatibility context: unsupported".into())
            .report();
        assert_eq!(r.summary, GL_DRIVER_SUMMARY);
        assert!(r.detail.contains("unsupported"));

        let r = InitError::Injected.report();
        assert!(r.detail.contains("GOR_3D_FAULT=bad-gl"));

        let r = InitError::Panicked("display produced no GL configs".into()).report();
        assert_eq!(r.summary, "The 3D worker could not start");
        assert!(r.detail.contains("no GL configs"));
        assert_eq!(r.remedy, "Retry, or keep using the 2D view");
    }

    #[test]
    fn oversized_frames_map_to_a_polite_refusal() {
        let e = validate_frame_size(20_000, 100, None).unwrap_err();
        let r = request::frame_size(&e);
        assert!(r.summary.contains("too large"));
        assert!(r.detail.contains("20000 x 100"));
        let e = validate_frame_size(9000, 9000, Some(16384)).unwrap_err();
        assert!(request::frame_size(&e).detail.contains("81000000"));
    }

    #[test]
    fn request_reports_have_all_three_parts() {
        for r in [
            request::no_scene(),
            request::scene_build(&"patch too small"),
            request::terrain_update(&"outside"),
            request::render(&"read_pixels failed"),
            request::pick_before_frame(),
            request::bad_camera("distance 0"),
            request::bad_pick_coordinates(2.0, -1.0),
            request::shared_memory("Local\\x", &"not found"),
            request::shared_memory_missing(),
            request::shared_memory_small(10, 5),
            request::version_mismatch(2, 1),
            request::protocol("desync"),
            request::mujoco_error("bad"),
            request::unreadable("snapshot", &"eof"),
            request::panicked(&"boom"),
        ] {
            assert!(
                !r.summary.is_empty() && !r.detail.is_empty() && !r.remedy.is_empty(),
                "{r:?}"
            );
        }
        assert!(
            request::unreadable("scene description", &"eof")
                .summary
                .contains("scene description")
        );
    }

    #[test]
    fn fault_injection_values_parse() {
        use FaultInjection::*;
        for (text, want) in [
            ("", None),
            ("none", None),
            ("abort", Abort),
            ("timeout", Timeout),
            ("bad-gl", BadGl),
            ("abort-late", AbortLate),
            ("timeout-late", TimeoutLate),
            (" abort ", Abort),
        ] {
            assert_eq!(FaultInjection::parse(text), Ok(want), "{text:?}");
        }
        assert!(
            FaultInjection::parse("explode")
                .unwrap_err()
                .contains("unknown GOR_3D_FAULT")
        );
    }
}
