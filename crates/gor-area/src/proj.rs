//! The local frame: a transverse Mercator projection on WGS84, implemented here with the
//! Krüger n-series to sixth order (Karney 2011, "Transverse Mercator with an accuracy of a few
//! nanometres"). No PROJ dependency.
//!
//! The pack frame is `+proj=tmerc +lat_0=<olat> +lon_0=<olon> +k=1 +x_0=0 +y_0=0 +ellps=WGS84
//! +units=m` with the origin rounded to 1e-7 degree, so a reader can rebuild it from the manifest.
//! `x` is east and `y` is north, in metres, from the origin. The same series with `k0 = 0.9996`
//! and a false easting of 500 km is UTM, which the unit tests use for known values.
//!
//! Accuracy: the series is truncated at n^6 (n = 1.7e-3), which is better than a micrometre within
//! 4,000 km of the central meridian; the area tool works within 12 km of the origin.

const A: f64 = 6_378_137.0;
const F: f64 = 1.0 / 298.257_223_563;

/// A transverse Mercator projection.
#[derive(Clone, Debug)]
pub struct TransverseMercator {
    lon0_rad: f64,
    x0: f64,
    y0: f64,
    /// Rectifying radius times `k0`.
    big_a: f64,
    e: f64,
    alpha: [f64; 6],
    beta: [f64; 6],
    delta: [f64; 6],
    /// Northing of the origin latitude before `y0` (so that the origin maps to `y0`).
    xi0: f64,
}

impl TransverseMercator {
    /// Projection with central meridian `lon0_deg`, origin latitude `lat0_deg`, scale `k0`, and
    /// false easting/northing `x0`/`y0` in metres.
    pub fn new(lon0_deg: f64, lat0_deg: f64, k0: f64, x0: f64, y0: f64) -> Self {
        let n = F / (2.0 - F);
        let n2 = n * n;
        let n3 = n2 * n;
        let n4 = n2 * n2;
        let n5 = n4 * n;
        let n6 = n3 * n3;
        let e = (F * (2.0 - F)).sqrt();
        let big_a = A / (1.0 + n) * (1.0 + n2 / 4.0 + n4 / 64.0 + n6 / 256.0);
        let alpha = [
            n / 2.0 - 2.0 * n2 / 3.0 + 5.0 * n3 / 16.0 + 41.0 * n4 / 180.0 - 127.0 * n5 / 288.0
                + 7891.0 * n6 / 37800.0,
            13.0 * n2 / 48.0 - 3.0 * n3 / 5.0 + 557.0 * n4 / 1440.0 + 281.0 * n5 / 630.0
                - 1_983_433.0 * n6 / 1_935_360.0,
            61.0 * n3 / 240.0 - 103.0 * n4 / 140.0 + 15061.0 * n5 / 26880.0 + 167_603.0 * n6 / 181_440.0,
            49561.0 * n4 / 161_280.0 - 179.0 * n5 / 168.0 + 6_601_661.0 * n6 / 7_257_600.0,
            34729.0 * n5 / 80640.0 - 3_418_889.0 * n6 / 1_995_840.0,
            212_378_941.0 * n6 / 319_334_400.0,
        ];
        let beta = [
            n / 2.0 - 2.0 * n2 / 3.0 + 37.0 * n3 / 96.0 - n4 / 360.0 - 81.0 * n5 / 512.0 + 96199.0 * n6 / 604_800.0,
            n2 / 48.0 + n3 / 15.0 - 437.0 * n4 / 1440.0 + 46.0 * n5 / 105.0 - 1_118_711.0 * n6 / 3_870_720.0,
            17.0 * n3 / 480.0 - 37.0 * n4 / 840.0 - 209.0 * n5 / 4480.0 + 5569.0 * n6 / 90720.0,
            4397.0 * n4 / 161_280.0 - 11.0 * n5 / 504.0 - 830_251.0 * n6 / 7_257_600.0,
            4583.0 * n5 / 161_280.0 - 108_847.0 * n6 / 3_991_680.0,
            20_648_693.0 * n6 / 638_668_800.0,
        ];
        let delta = [
            2.0 * n - 2.0 * n2 / 3.0 - 2.0 * n3 + 116.0 * n4 / 45.0 + 26.0 * n5 / 45.0 - 2854.0 * n6 / 675.0,
            7.0 * n2 / 3.0 - 8.0 * n3 / 5.0 - 227.0 * n4 / 45.0 + 2704.0 * n5 / 315.0 + 2323.0 * n6 / 945.0,
            56.0 * n3 / 15.0 - 136.0 * n4 / 35.0 - 1262.0 * n5 / 105.0 + 73814.0 * n6 / 2835.0,
            4279.0 * n4 / 630.0 - 332.0 * n5 / 35.0 - 399_572.0 * n6 / 14175.0,
            4174.0 * n5 / 315.0 - 144_838.0 * n6 / 6237.0,
            601_676.0 * n6 / 22275.0,
        ];
        let mut p = TransverseMercator {
            lon0_rad: lon0_deg.to_radians(),
            x0,
            y0,
            big_a: k0 * big_a,
            e,
            alpha,
            beta,
            delta,
            xi0: 0.0,
        };
        // Northing of the origin latitude on the central meridian.
        let (_, xi) = p.xi_eta(lat0_deg.to_radians(), 0.0);
        p.xi0 = xi;
        p
    }

    /// `(eta, xi)` of the Gauss–Krüger series for geodetic latitude `phi` and longitude offset `lam`.
    fn xi_eta(&self, phi: f64, lam: f64) -> (f64, f64) {
        let tau = phi.tan();
        let sigma = (self.e * (self.e * tau / (1.0 + tau * tau).sqrt()).atanh()).sinh();
        let tau_p = tau * (1.0 + sigma * sigma).sqrt() - sigma * (1.0 + tau * tau).sqrt();
        let xi_p = tau_p.atan2(lam.cos());
        let eta_p = (lam.sin() / (tau_p * tau_p + lam.cos() * lam.cos()).sqrt()).asinh();
        let mut xi = xi_p;
        let mut eta = eta_p;
        for (j, a) in self.alpha.iter().enumerate() {
            let k = 2.0 * (j as f64 + 1.0);
            xi += a * (k * xi_p).sin() * (k * eta_p).cosh();
            eta += a * (k * xi_p).cos() * (k * eta_p).sinh();
        }
        (eta, xi)
    }

    /// Longitude/latitude in degrees to local `(x, y)` metres.
    pub fn forward(&self, lon_deg: f64, lat_deg: f64) -> (f64, f64) {
        let mut lam = lon_deg.to_radians() - self.lon0_rad;
        // Normalise to (-pi, pi].
        while lam > std::f64::consts::PI {
            lam -= 2.0 * std::f64::consts::PI;
        }
        while lam <= -std::f64::consts::PI {
            lam += 2.0 * std::f64::consts::PI;
        }
        let (eta, xi) = self.xi_eta(lat_deg.to_radians(), lam);
        (self.x0 + self.big_a * eta, self.y0 + self.big_a * (xi - self.xi0))
    }

    /// Local `(x, y)` metres to longitude/latitude in degrees.
    pub fn inverse(&self, x: f64, y: f64) -> (f64, f64) {
        let eta = (x - self.x0) / self.big_a;
        let xi = (y - self.y0) / self.big_a + self.xi0;
        let mut xi_p = xi;
        let mut eta_p = eta;
        for (j, b) in self.beta.iter().enumerate() {
            let k = 2.0 * (j as f64 + 1.0);
            xi_p -= b * (k * xi).sin() * (k * eta).cosh();
            eta_p -= b * (k * xi).cos() * (k * eta).sinh();
        }
        let chi = (xi_p.sin() / eta_p.cosh()).asin();
        let mut phi = chi;
        for (j, d) in self.delta.iter().enumerate() {
            phi += d * (2.0 * (j as f64 + 1.0) * chi).sin();
        }
        let lam = eta_p.sinh().atan2(xi_p.cos());
        ((self.lon0_rad + lam).to_degrees(), phi.to_degrees())
    }
}

/// The pack's local frame: origin rounded to 1e-7 degree, `k = 1`, no false origin.
#[derive(Clone, Debug)]
pub struct Frame {
    pub origin_lon_e7: i64,
    pub origin_lat_e7: i64,
    tm: TransverseMercator,
}

impl Frame {
    pub fn new(origin_lon_e7: i64, origin_lat_e7: i64) -> Self {
        let lon0 = origin_lon_e7 as f64 / 1e7;
        let lat0 = origin_lat_e7 as f64 / 1e7;
        Frame { origin_lon_e7, origin_lat_e7, tm: TransverseMercator::new(lon0, lat0, 1.0, 0.0, 0.0) }
    }

    pub fn lon0(&self) -> f64 {
        self.origin_lon_e7 as f64 / 1e7
    }
    pub fn lat0(&self) -> f64 {
        self.origin_lat_e7 as f64 / 1e7
    }

    /// The equivalent PROJ string, written into the manifest and the attribution file.
    pub fn proj_string(&self) -> String {
        format!(
            "+proj=tmerc +lat_0={:.7} +lon_0={:.7} +k=1 +x_0=0 +y_0=0 +ellps=WGS84 +units=m +no_defs",
            self.lat0(),
            self.lon0()
        )
    }

    pub fn to_local(&self, lon: f64, lat: f64) -> (f64, f64) {
        self.tm.forward(lon, lat)
    }

    pub fn to_lonlat(&self, x: f64, y: f64) -> (f64, f64) {
        self.tm.inverse(x, y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utm36() -> TransverseMercator {
        TransverseMercator::new(33.0, 0.0, 0.9996, 500_000.0, 0.0)
    }

    /// Known values from PROJ (pyproj 3.x, EPSG:4326 -> EPSG:32636, the exact Poder/Engsager algorithm).
    #[test]
    fn utm_zone_36_known_values_within_a_millimetre() {
        let known: [(f64, f64, f64, f64); 5] = [
            (30.0, 50.0, 285_015.763_265_172_9, 5_542_944.018_649_102),
            (33.0, 50.45, 499_999.999_999_999_53, 5_588_665.709_324_606),
            (35.5, 48.3, 685_398.286_113_259_3, 5_352_665.735_583_625),
            (24.0, 49.84, -146_686.834_274_01, 5_559_805.378_626_805),
            (31.0, 46.4, 346_256.591_784_87, 5_140_435.375_597_893),
        ];
        let p = utm36();
        for (lon, lat, e, n) in known {
            let (x, y) = p.forward(lon, lat);
            assert!((x - e).abs() < 1e-3 && (y - n).abs() < 1e-3, "({lon},{lat}): got ({x},{y}) want ({e},{n})");
            let (lo, la) = p.inverse(e, n);
            assert!((lo - lon).abs() < 1e-9 && (la - lat).abs() < 1e-9, "inverse ({lo},{la})");
        }
    }

    /// Known values for the Fastiv local frame (PROJ tmerc, lat_0 = 50.052, lon_0 = 29.877, k = 1).
    #[test]
    fn local_frame_known_values_within_a_millimetre() {
        let f = Frame::new(298_770_000, 500_520_000);
        let known: [(f64, f64, f64, f64); 4] = [
            (29.877, 50.052, 0.0, 0.0),
            (29.9575, 50.1038, 5_759.071_953_371_612, 5_764.847_176_430_468),
            (29.95, 50.0, 5_233.789_769_709_957, -5_781.383_266_595_735),
            (29.8, 50.2, -5_497.637_002_840_513, 16_465.098_883_834_362),
        ];
        for (lon, lat, x0, y0) in known {
            let (x, y) = f.to_local(lon, lat);
            assert!((x - x0).abs() < 1e-3 && (y - y0).abs() < 1e-3, "({lon},{lat}) -> ({x},{y}) want ({x0},{y0})");
        }
        assert!(f.proj_string().starts_with("+proj=tmerc +lat_0=50.0520000 +lon_0=29.8770000 +k=1"));
    }

    #[test]
    fn round_trip_over_12_km_is_below_one_centimetre() {
        let f = Frame::new(240_000_000, 497_000_000);
        let mut worst: f64 = 0.0;
        for ix in -6..=6 {
            for iy in -6..=6 {
                let (x, y) = (f64::from(ix) * 1000.0, f64::from(iy) * 1000.0);
                let (lon, lat) = f.to_lonlat(x, y);
                let (x2, y2) = f.to_local(lon, lat);
                worst = worst.max((x - x2).hypot(y - y2));
            }
        }
        assert!(worst < 0.01, "worst round-trip error {worst} m");
        assert!(worst < 1e-6, "in fact the series is exact to micrometres: {worst}");
    }
}
