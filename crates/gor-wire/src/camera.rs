//! MuJoCo free-camera maths, reimplemented on the host side.
//!
//! World frame: x = east, y = north, z = up, metres. On the wire the camera is given in
//! **exercise-wide metres** (the same frame as `gor_core::scene3d::OrbitCamera`); the worker
//! subtracts the scene origin before it hands the camera to MuJoCo.
//!
//! MuJoCo's free camera (`mjv_cameraFrame`, `mjCAMERA_FREE`) is an orbit camera:
//!
//! ```text
//! forward = ( cos(el) cos(az),  cos(el) sin(az), sin(el))
//! up      = (-sin(el) cos(az), -sin(el) sin(az), cos(el))
//! right   = ( sin(az),         -cos(az),         0      )
//! eye     = lookat - distance * forward
//! ```
//!
//! with azimuth and elevation in degrees. `azimuth = 90` looks north with east on the right;
//! `elevation = -90` looks straight down and, with `azimuth = 90`, gives a north-up map view.

use crate::FOVY_DEG;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub lookat: [f64; 3],
    pub distance: f64,
    /// Degrees, counter-clockwise from +x (east) seen from above.
    pub azimuth: f64,
    /// Degrees, negative looks down.
    pub elevation: f64,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            lookat: [0.0; 3],
            distance: 400.0,
            azimuth: 90.0,
            elevation: -35.0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CameraFrame {
    pub eye: [f64; 3],
    pub forward: [f64; 3],
    pub up: [f64; 3],
    pub right: [f64; 3],
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

impl Camera {
    pub fn frame(&self) -> CameraFrame {
        let (sa, ca) = self.azimuth.to_radians().sin_cos();
        let (se, ce) = self.elevation.to_radians().sin_cos();
        let forward = [ce * ca, ce * sa, se];
        let up = [-se * ca, -se * sa, ce];
        let right = [sa, -ca, 0.0];
        let eye = [
            self.lookat[0] - self.distance * forward[0],
            self.lookat[1] - self.distance * forward[1],
            self.lookat[2] - self.distance * forward[2],
        ];
        CameraFrame {
            eye,
            forward,
            up,
            right,
        }
    }

    /// Projects a world point to normalised image coordinates measured from the image's
    /// **top-left** corner (the egui convention), for an image of `aspect = width / height`.
    /// Returns `None` when the point is behind the camera.
    pub fn project(&self, point: [f64; 3], aspect: f64) -> Option<[f64; 2]> {
        let f = self.frame();
        let rel = [
            point[0] - f.eye[0],
            point[1] - f.eye[1],
            point[2] - f.eye[2],
        ];
        let depth = dot(rel, f.forward);
        if depth <= 1e-9 {
            return None;
        }
        let half_v = (FOVY_DEG.to_radians() * 0.5).tan();
        let ndc_x = dot(rel, f.right) / (depth * half_v * aspect);
        let ndc_y = dot(rel, f.up) / (depth * half_v);
        Some([(ndc_x + 1.0) * 0.5, (1.0 - ndc_y) * 0.5])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn north_up_top_down() {
        let cam = Camera {
            lookat: [0.0; 3],
            distance: 100.0,
            azimuth: 90.0,
            elevation: -90.0,
        };
        let f = cam.frame();
        assert!((f.eye[2] - 100.0).abs() < 1e-9);
        assert!((f.up[1] - 1.0).abs() < 1e-9, "north is up: {:?}", f.up);
        assert!(
            (f.right[0] - 1.0).abs() < 1e-9,
            "east is right: {:?}",
            f.right
        );
        // A point to the north-east lands in the top-right quadrant of the image.
        let p = cam.project([10.0, 10.0, 0.0], 1.0).unwrap();
        assert!(p[0] > 0.5 && p[1] < 0.5, "{p:?}");
    }

    #[test]
    fn lookat_projects_to_centre() {
        let cam = Camera {
            lookat: [12.0, -7.0, 33.0],
            distance: 20.0,
            azimuth: 37.0,
            elevation: -25.0,
        };
        let p = cam.project(cam.lookat, 1.6).unwrap();
        assert!((p[0] - 0.5).abs() < 1e-12 && (p[1] - 0.5).abs() < 1e-12);
    }
}
