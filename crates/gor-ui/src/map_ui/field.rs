//! The rectangle of a field to convert: geometry, limits and validation.
//!
//! A field is a lon/lat box inside Ukraine's bounding box with each side between
//! [`MIN_KM`] and [`MAX_KM`] (the limits `gor-area` enforces). Everything here is plain
//! arithmetic on degrees so it can be tested without a window.

/// Ukraine's bounding box the tool accepts: west, south, east, north in degrees.
pub const UKRAINE: (f64, f64, f64, f64) = (22.0, 44.0, 40.5, 52.6);
/// Smallest and largest side of a field, km.
pub const MIN_KM: f64 = 1.0;
pub const MAX_KM: f64 = 12.0;
/// Side of the square a plain click selects, km.
pub const DEFAULT_KM: f64 = 6.0;
/// Kilometres per degree of latitude (mean Earth radius).
const KM_PER_DEG: f64 = 111.195;
/// The sizes sent to the tool stay this far inside its limits so rounding cannot push a
/// field over the edge (the tool measures in its own projection).
const EDGE_MARGIN_KM: f64 = 0.01;

/// A lon/lat box, degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FieldRect {
    pub west: f64,
    pub south: f64,
    pub east: f64,
    pub north: f64,
}

/// Why a size or position was changed, shown beside the field.
pub type Note = Option<String>;

fn km_per_deg_lon(lat: f64) -> f64 {
    KM_PER_DEG * lat.to_radians().cos()
}

impl FieldRect {
    /// Centre, as (lat, lon).
    pub fn centre(&self) -> (f64, f64) {
        ((self.south + self.north) * 0.5, (self.west + self.east) * 0.5)
    }

    /// Width (east-west) and height (north-south) in km.
    pub fn size_km(&self) -> (f64, f64) {
        let (lat, _) = self.centre();
        ((self.east - self.west) * km_per_deg_lon(lat), (self.north - self.south) * KM_PER_DEG)
    }

    /// `"5.8 x 5.8 km"`.
    pub fn size_label(&self) -> String {
        let (w, h) = self.size_km();
        format!("{w:.1} x {h:.1} km")
    }

    /// `(west, south, east, north)`.
    pub fn bbox(&self) -> (f64, f64, f64, f64) {
        (self.west, self.south, self.east, self.north)
    }

    /// The `--bbox` argument for the tool: sides pulled just inside the limits.
    pub fn bbox_arg(&self) -> String {
        let r = self.limited(MIN_KM + EDGE_MARGIN_KM, MAX_KM - EDGE_MARGIN_KM);
        format!("{:.6},{:.6},{:.6},{:.6}", r.west, r.south, r.east, r.north)
    }

    /// The same box with each side forced into `[lo, hi]` km about its centre.
    fn limited(&self, lo: f64, hi: f64) -> FieldRect {
        let (lat, lon) = self.centre();
        let (w, h) = self.size_km();
        let (w, h) = (w.clamp(lo, hi), h.clamp(lo, hi));
        Self::from_centre_km(lat, lon, w, h)
    }

    fn from_centre_km(lat: f64, lon: f64, w_km: f64, h_km: f64) -> FieldRect {
        let (dlon, dlat) = (w_km / km_per_deg_lon(lat) * 0.5, h_km / KM_PER_DEG * 0.5);
        FieldRect { west: lon - dlon, south: lat - dlat, east: lon + dlon, north: lat + dlat }
    }

    /// A square of `km` per side about a centre, shifted to lie inside Ukraine's box. The size
    /// is not checked here (see [`check_size`]).
    pub fn square(lat: f64, lon: f64, km: f64) -> FieldRect {
        Self::from_centre_km(lat, lon, km, km).inside_ukraine()
    }

    /// Shift (never resize) so the box lies inside [`UKRAINE`]. A box larger than Ukraine's
    /// box is not expected (the limits are far smaller).
    pub fn inside_ukraine(mut self) -> FieldRect {
        let (uw, us, ue, un) = UKRAINE;
        let dx = if self.west < uw { uw - self.west } else if self.east > ue { ue - self.east } else { 0.0 };
        let dy = if self.south < us { us - self.south } else if self.north > un { un - self.north } else { 0.0 };
        self.west += dx;
        self.east += dx;
        self.south += dy;
        self.north += dy;
        self
    }

    /// Whether the box lies inside Ukraine's box.
    pub fn is_inside_ukraine(&self) -> bool {
        let (uw, us, ue, un) = UKRAINE;
        self.west >= uw - 1e-9 && self.south >= us - 1e-9 && self.east <= ue + 1e-9 && self.north <= un + 1e-9
    }

    /// The box dragged out from a fixed `anchor` corner to `to`. Each side is held to
    /// [`MIN_KM`]..[`MAX_KM`]; the note says so when a side had to be changed.
    pub fn from_corners(anchor: (f64, f64), to: (f64, f64)) -> (FieldRect, Note) {
        // (lon, lat) pairs.
        let mut note = None;
        let mut side = |delta_km: f64, what: &str| {
            let sign = if delta_km < 0.0 { -1.0 } else { 1.0 };
            let a = delta_km.abs();
            if a > MAX_KM {
                note = Some(format!("A field is at most {MAX_KM:.0} km per side; the {what} was held at {MAX_KM:.0} km."));
                sign * MAX_KM
            } else if a < MIN_KM {
                note = note.take().or(Some(format!("A field is at least {MIN_KM:.0} km per side; the {what} was widened to {MIN_KM:.0} km.")));
                sign * MIN_KM
            } else {
                delta_km
            }
        };
        let dy = side((to.1 - anchor.1) * KM_PER_DEG, "height");
        let kx = km_per_deg_lon(anchor.1 + dy / KM_PER_DEG * 0.5);
        let dx = side((to.0 - anchor.0) * kx, "width");
        let far = (anchor.0 + dx / kx, anchor.1 + dy / KM_PER_DEG);
        let r = FieldRect {
            west: anchor.0.min(far.0),
            east: anchor.0.max(far.0),
            south: anchor.1.min(far.1),
            north: anchor.1.max(far.1),
        };
        let moved = r.inside_ukraine();
        if moved != r && note.is_none() {
            note = Some("The field was moved to stay inside Ukraine.".into());
        }
        (moved, note)
    }

    /// The box moved by a delta in degrees, kept inside Ukraine.
    pub fn moved(&self, dlon: f64, dlat: f64) -> FieldRect {
        let (w, h) = self.size_km();
        let (lat, lon) = self.centre();
        Self::from_centre_km(lat + dlat, lon + dlon, w, h).inside_ukraine()
    }
}

/// Check a side length typed in km. The message names the limit.
pub fn check_size(text: &str) -> Result<f64, String> {
    let v: f64 = text
        .trim()
        .replace(',', ".")
        .parse()
        .map_err(|_| format!("Size must be a number of km between {MIN_KM:.0} and {MAX_KM:.0}, for example 6."))?;
    if !v.is_finite() || !(MIN_KM..=MAX_KM).contains(&v) {
        return Err(format!("Size {v} km is outside the allowed {MIN_KM:.0} to {MAX_KM:.0} km per side."));
    }
    Ok(v)
}

/// Check a latitude typed in degrees against Ukraine's range.
pub fn check_lat(text: &str) -> Result<f64, String> {
    let (_, s, _, n) = UKRAINE;
    let v: f64 = text.trim().replace(',', ".").parse().map_err(|_| "Latitude must be a number of degrees, for example 50.45.".to_string())?;
    if !v.is_finite() || !(s..=n).contains(&v) {
        return Err(format!("Latitude {v} is outside Ukraine's range {s} to {n} degrees."));
    }
    Ok(v)
}

/// Check a longitude typed in degrees against Ukraine's range.
pub fn check_lon(text: &str) -> Result<f64, String> {
    let (w, _, e, _) = UKRAINE;
    let v: f64 = text.trim().replace(',', ".").parse().map_err(|_| "Longitude must be a number of degrees, for example 30.52.".to_string())?;
    if !v.is_finite() || !(w..=e).contains(&v) {
        return Err(format!("Longitude {v} is outside Ukraine's range {w} to {e} degrees."));
    }
    Ok(v)
}

/// The three numeric fields beside the map, as the user typed them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FieldInputs {
    pub lat: String,
    pub lon: String,
    pub size: String,
}

/// The message beside each numeric field (`None` when that field is fine).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FieldErrors {
    pub lat: Option<String>,
    pub lon: Option<String>,
    pub size: Option<String>,
}

impl FieldErrors {
    pub fn any(&self) -> bool {
        self.lat.is_some() || self.lon.is_some() || self.size.is_some()
    }
}

impl FieldInputs {
    /// The text of a rectangle: centre to five decimals, side as the mean of both sides.
    pub fn of(r: &FieldRect) -> Self {
        let (lat, lon) = r.centre();
        let (w, h) = r.size_km();
        Self { lat: format!("{lat:.5}"), lon: format!("{lon:.5}"), size: format!("{:.1}", (w + h) * 0.5) }
    }

    /// Validate the three fields and build the square they describe (shifted inside Ukraine).
    pub fn parse(&self) -> Result<FieldRect, FieldErrors> {
        let (lat, lon, size) = (check_lat(&self.lat), check_lon(&self.lon), check_size(&self.size));
        match (lat, lon, size) {
            (Ok(lat), Ok(lon), Ok(km)) => Ok(FieldRect::square(lat, lon, km)),
            (lat, lon, size) => Err(FieldErrors { lat: lat.err(), lon: lon.err(), size: size.err() }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn a_square_has_the_asked_size_and_stays_inside_ukraine() {
        let r = FieldRect::square(50.0, 30.0, 6.0);
        let (w, h) = r.size_km();
        assert!(close(w, 6.0, 0.01) && close(h, 6.0, 0.01), "{w} {h}");
        assert_eq!(r.size_label(), "6.0 x 6.0 km");
        assert!(close(r.centre().0, 50.0, 1e-9) && close(r.centre().1, 30.0, 1e-9));
        // At the corner of Ukraine's box it is shifted, not shrunk.
        let c = FieldRect::square(44.0, 22.0, 6.0);
        assert!(c.is_inside_ukraine());
        assert!(close(c.size_km().0, 6.0, 0.01));
        assert!(c.west >= 22.0 && c.south >= 44.0);
        let ne = FieldRect::square(52.6, 40.5, 12.0);
        assert!(ne.is_inside_ukraine() && close(ne.size_km().1, 12.0, 0.01));
    }

    #[test]
    fn dragging_clamps_each_side_and_says_why() {
        let (r, note) = FieldRect::from_corners((30.0, 50.0), (30.05, 50.04));
        assert!(note.is_none(), "{note:?}");
        assert!(r.west == 30.0 && r.south == 50.0 && r.east > 30.0 && r.north > 50.0);
        // Dragging south-west of the anchor keeps the anchor corner fixed.
        let (r, _) = FieldRect::from_corners((30.0, 50.0), (29.95, 49.96));
        assert!(r.east == 30.0 && r.north == 50.0);
        // Too big.
        let (r, note) = FieldRect::from_corners((30.0, 50.0), (31.0, 51.0));
        let (w, h) = r.size_km();
        assert!(close(w, 12.0, 0.01) && close(h, 12.0, 0.01), "{w} {h}");
        assert!(note.unwrap().contains("at most 12 km"));
        // Too small (a click without a drag).
        let (r, note) = FieldRect::from_corners((30.0, 50.0), (30.0001, 50.0001));
        assert!(close(r.size_km().0, 1.0, 0.01));
        assert!(note.unwrap().contains("at least 1 km"));
    }

    #[test]
    fn dragging_outside_ukraine_moves_the_box_in() {
        let (r, note) = FieldRect::from_corners((40.4, 50.0), (40.9, 50.05));
        assert!(r.is_inside_ukraine());
        assert!(note.is_some());
    }

    #[test]
    fn moving_keeps_the_size_and_the_bounds() {
        let r = FieldRect::square(50.0, 30.0, 6.0);
        let m = r.moved(0.5, -0.2);
        assert!(close(m.size_km().0, r.size_km().0, 1e-9));
        assert!(close(m.centre().1, r.centre().1 + 0.5, 1e-9));
        let far = r.moved(100.0, 100.0);
        assert!(far.is_inside_ukraine());
    }

    #[test]
    fn sizes_are_checked_with_a_message_naming_the_limit() {
        assert_eq!(check_size("6"), Ok(6.0));
        assert_eq!(check_size(" 5,8 "), Ok(5.8));
        for bad in ["0.5", "13", "-2", "abc", "", "nan"] {
            let e = check_size(bad).unwrap_err();
            assert!(e.contains("1") && e.contains("12"), "{bad}: {e}");
        }
        assert!(check_size("15").unwrap_err().contains("outside the allowed 1 to 12 km"));
    }

    #[test]
    fn coordinates_are_checked_against_ukraine() {
        assert_eq!(check_lat("50.45"), Ok(50.45));
        assert!(check_lat("60").unwrap_err().contains("44 to 52.6"));
        assert!(check_lat("x").is_err());
        assert_eq!(check_lon("30,52"), Ok(30.52));
        assert!(check_lon("10").unwrap_err().contains("22 to 40.5"));
    }

    #[test]
    fn inputs_round_trip_and_report_per_field() {
        let r = FieldRect::square(50.1, 30.2, 5.0);
        let text = FieldInputs::of(&r);
        let back = text.parse().unwrap();
        assert!(close(back.centre().0, 50.1, 1e-4) && close(back.centre().1, 30.2, 1e-4));
        assert!(close(back.size_km().0, 5.0, 0.05));
        let bad = FieldInputs { lat: "70".into(), lon: "30".into(), size: "20".into() };
        let e = bad.parse().unwrap_err();
        assert!(e.lat.is_some() && e.lon.is_none() && e.size.is_some() && e.any());
    }

    #[test]
    fn the_bbox_argument_stays_inside_the_tools_size_limits() {
        for km in [1.0, 6.0, 12.0] {
            let arg = FieldRect::square(50.0, 30.0, km).bbox_arg();
            let v: Vec<f64> = arg.split(',').map(|t| t.parse().unwrap()).collect();
            let r = FieldRect { west: v[0], south: v[1], east: v[2], north: v[3] };
            let (w, h) = r.size_km();
            assert!((1.0..=12.0).contains(&w) && (1.0..=12.0).contains(&h), "{km}: {w} {h}");
        }
    }
}
