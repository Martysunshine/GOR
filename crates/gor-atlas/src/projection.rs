//! Geographic coordinates and the atlas map projection.
//!
//! The atlas is reference display data, so this module uses `f64` freely.
//! Nothing here reaches canonical simulation state.

use crate::manifest::AtlasManifest;

/// Mean Earth radius (IUGG R1), kilometres. Used for the projection scale and
/// for great-circle distances.
pub const EARTH_RADIUS_KM: f64 = 6371.0088;

/// A WGS84 longitude/latitude in decimal degrees (east and north positive).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LonLat {
    pub lon: f64,
    pub lat: f64,
}

impl LonLat {
    pub const fn new(lon: f64, lat: f64) -> Self {
        Self { lon, lat }
    }

    /// Great-circle (haversine) distance on a sphere of [`EARTH_RADIUS_KM`].
    pub fn distance_km(self, other: LonLat) -> f64 {
        let (p1, p2) = (self.lat.to_radians(), other.lat.to_radians());
        let dp = p2 - p1;
        let dl = (other.lon - self.lon).to_radians();
        let h = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
        2.0 * EARTH_RADIUS_KM * h.sqrt().min(1.0).asin()
    }
}

/// Equirectangular projection on a sphere of [`EARTH_RADIUS_KM`]:
///
/// * `x = R · (lon − central_meridian) · cos(standard_parallel)` (km, east),
/// * `y = R · lat` (km, north).
///
/// The origin is at (central meridian, equator), so `x` grows east and `y`
/// grows north. The region's `y` values are therefore large (about
/// 4 800–6 300 km); use [`Projection::bounds_km`] to frame a view.
/// Scale is true along the standard parallel and along every meridian.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Projection {
    pub central_meridian_deg: f64,
    pub standard_parallel_deg: f64,
    /// Kilometres per degree of longitude (at every latitude, by construction).
    pub km_per_deg_lon: f64,
    /// Kilometres per degree of latitude.
    pub km_per_deg_lat: f64,
}

impl Projection {
    pub fn new(central_meridian_deg: f64, standard_parallel_deg: f64) -> Projection {
        let km_per_deg_lat = EARTH_RADIUS_KM * std::f64::consts::PI / 180.0;
        Projection {
            central_meridian_deg,
            standard_parallel_deg,
            km_per_deg_lon: km_per_deg_lat * standard_parallel_deg.to_radians().cos(),
            km_per_deg_lat,
        }
    }

    pub fn from_manifest(m: &AtlasManifest) -> Projection {
        Projection::new(m.projection.central_meridian_deg, m.projection.standard_parallel_deg)
    }

    /// Kilometres: `[x east, y north]`.
    pub fn project(&self, p: LonLat) -> [f64; 2] {
        [(p.lon - self.central_meridian_deg) * self.km_per_deg_lon, p.lat * self.km_per_deg_lat]
    }

    /// Inverse of [`Projection::project`].
    pub fn unproject(&self, xy: [f64; 2]) -> LonLat {
        LonLat { lon: xy[0] / self.km_per_deg_lon + self.central_meridian_deg, lat: xy[1] / self.km_per_deg_lat }
    }

    /// The manifest bounds in kilometres: `(min [x, y], max [x, y])`, i.e.
    /// (south-west corner, north-east corner). Exact, since the projection is
    /// separable and linear in each axis.
    pub fn bounds_km(&self, m: &AtlasManifest) -> ([f64; 2], [f64; 2]) {
        let b = &m.bounds;
        (self.project(LonLat::new(b.west_deg, b.south_deg)), self.project(LonLat::new(b.east_deg, b.north_deg)))
    }
}
