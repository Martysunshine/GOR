//! Choosing an area: validation (Ukraine, 1 to 12 km), the local frame and the chunk grid, the DEM
//! tiles and OSM requests it needs, and the `plan` report.

use crate::dem;
use crate::error::AreaError;
use crate::net::{Cache, DEM_BASE_URL};
use crate::osm::{self, BBox};
use crate::proj::Frame;
use crate::world::{CELLS_PER_SIDE, CHUNK_MM};
use serde_json::{Value, json};

/// Ukraine's bounding box: west, south, east, north (degrees). Areas outside are refused.
pub const UKRAINE: (f64, f64, f64, f64) = (22.0, 44.0, 40.5, 52.6);
pub const MIN_SIZE_KM: f64 = 1.0;
pub const MAX_SIZE_KM: f64 = 12.0;
pub const DEFAULT_SIZE_KM: f64 = 6.0;
/// A GLO-30 tile is 20 to 60 MB; the Fastiv tile (N50E029) is 29.6 MB.
pub const DEM_TILE_BYTES_ESTIMATE: u64 = 32_000_000;

const M_PER_DEG_LAT: f64 = 111_320.0;

/// Width and height of a lon/lat box in kilometres (the same flat estimate the size limit uses).
pub fn size_km(w: f64, s: f64, e: f64, n: f64) -> (f64, f64) {
    ((e - w) * M_PER_DEG_LAT * ((s + n) / 2.0).to_radians().cos() / 1000.0, (n - s) * M_PER_DEG_LAT / 1000.0)
}

/// `(west, south, east, north)` of a square of `size_km` around a centre.
pub fn bbox_from_centre(lat: f64, lon: f64, size_km: f64) -> (f64, f64, f64, f64) {
    let half_m = size_km * 500.0;
    let dlat = half_m / M_PER_DEG_LAT;
    let dlon = half_m / (M_PER_DEG_LAT * lat.to_radians().cos());
    (lon - dlon, lat - dlat, lon + dlon, lat + dlat)
}

/// Refuse a box that is malformed, outside Ukraine, or smaller than 1 km / larger than 12 km a side.
pub fn check_bbox(w: f64, s: f64, e: f64, n: f64) -> Result<(), AreaError> {
    let remedy = "use --bbox W,S,E,N inside Ukraine (22.0-40.5 E, 44.0-52.6 N), or --centre LAT,LON --size-km 1..12";
    if ![w, s, e, n].iter().all(|v| v.is_finite()) {
        return Err(AreaError::usage("the area contains a coordinate that is not a number", remedy));
    }
    if !(w < e && s < n) {
        return Err(AreaError::usage(format!("the area must have west < east and south < north (got W={w}, S={s}, E={e}, N={n})"), remedy));
    }
    let (uw, us, ue, un) = UKRAINE;
    if w < uw || e > ue || s < us || n > un {
        return Err(AreaError::usage(
            format!(
                "the area ({w:.4}..{e:.4} E, {s:.4}..{n:.4} N) is not inside Ukraine's bounding box ({uw}-{ue} E, {us}-{un} N)"
            ),
            "choose an area inside Ukraine; this tool only builds Ukrainian areas",
        ));
    }
    let (wk, hk) = size_km(w, s, e, n);
    for (name, v) in [("width", wk), ("height", hk)] {
        if v > MAX_SIZE_KM + 0.001 {
            return Err(AreaError::usage(
                format!("the area is {v:.2} km {name}; the limit is {MAX_SIZE_KM} km per side"),
                "choose a smaller area (at most 12 km per side)",
            ));
        }
        if v < MIN_SIZE_KM - 0.001 {
            return Err(AreaError::usage(
                format!("the area is {v:.2} km {name}; the minimum is {MIN_SIZE_KM} km per side"),
                "choose a larger area (at least 1 km per side)",
            ));
        }
    }
    Ok(())
}

/// The frame, chunk grid and extents of one area.
#[derive(Clone, Debug)]
pub struct Area {
    pub frame: Frame,
    /// Requested W, S, E, N in degrees.
    pub requested: (f64, f64, f64, f64),
    pub cx0: i64,
    pub cy0: i64,
    pub nx: i64,
    pub ny: i64,
    /// Covered rectangle in local metres.
    pub rect: (f64, f64, f64, f64),
    /// Covered box in 1e-7 degree: west, south, east, north.
    pub cov_e7: (i64, i64, i64, i64),
    /// Lon/lat extent of the lattice (min lon, max lon, min lat, max lat).
    pub extent: (f64, f64, f64, f64),
}

impl Area {
    pub fn chunk_count(&self) -> i64 {
        self.nx * self.ny
    }
    pub fn size_m(&self) -> (i64, i64) {
        (self.nx * CHUNK_MM / 1000, self.ny * CHUNK_MM / 1000)
    }
    /// The Overpass bbox: the covered box plus 0.0005 degree.
    pub fn osm_bbox(&self) -> BBox {
        let (w, s, e, n) = self.cov_e7;
        BBox {
            south: s as f64 / 1e7 - 0.0005,
            west: w as f64 / 1e7 - 0.0005,
            north: n as f64 / 1e7 + 0.0005,
            east: e as f64 / 1e7 + 0.0005,
        }
    }
    pub fn dem_tiles(&self) -> Vec<String> {
        let (lo0, lo1, la0, la1) = self.extent;
        dem::tiles_for_extent(lo0, lo1, la0, la1)
    }
    pub fn dem_extent(&self) -> dem::Extent {
        let (lo0, lo1, la0, la1) = self.extent;
        dem::Extent { lon_min: lo0, lon_max: lo1, lat_min: la0, lat_max: la1 }
    }
}

/// Fix the frame (origin = south-west corner of the box unless given) and grow the box to whole chunks.
pub fn plan_area(bbox: (f64, f64, f64, f64), origin: Option<(f64, f64)>) -> Result<Area, AreaError> {
    let (west, south, east, north) = bbox;
    check_bbox(west, south, east, north)?;
    let (o_lon, o_lat) = origin.unwrap_or((west, south));
    let (o_lon_e7, o_lat_e7) = ((o_lon * 1e7).round_ties_even() as i64, (o_lat * 1e7).round_ties_even() as i64);
    let frame = Frame::new(o_lon_e7, o_lat_e7);
    let corners = [(west, south), (east, south), (west, north), (east, north)].map(|(lo, la)| frame.to_local(lo, la));
    let chunk_m = CHUNK_MM as f64 / 1000.0;
    let min_x = corners.iter().map(|c| c.0).fold(f64::INFINITY, f64::min);
    let max_x = corners.iter().map(|c| c.0).fold(f64::NEG_INFINITY, f64::max);
    let min_y = corners.iter().map(|c| c.1).fold(f64::INFINITY, f64::min);
    let max_y = corners.iter().map(|c| c.1).fold(f64::NEG_INFINITY, f64::max);
    let cx0 = (min_x / chunk_m).floor() as i64;
    let cx1 = (max_x / chunk_m).ceil() as i64 - 1;
    let cy0 = (min_y / chunk_m).floor() as i64;
    let cy1 = (max_y / chunk_m).ceil() as i64 - 1;
    let (nx, ny) = (cx1 - cx0 + 1, cy1 - cy0 + 1);
    let rect = (cx0 as f64 * chunk_m, cy0 as f64 * chunk_m, (cx1 + 1) as f64 * chunk_m, (cy1 + 1) as f64 * chunk_m);
    // Corners and a ring of points along the edges: the extremes of a curved rectangle.
    let (mut lo0, mut lo1, mut la0, mut la1) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
    let steps = 32;
    for k in 0..=steps {
        let t = f64::from(k) / f64::from(steps);
        let (x, y) = (rect.0 + (rect.2 - rect.0) * t, rect.1 + (rect.3 - rect.1) * t);
        for (px, py) in [(x, rect.1), (x, rect.3), (rect.0, y), (rect.2, y)] {
            let (lon, lat) = frame.to_lonlat(px, py);
            lo0 = lo0.min(lon);
            lo1 = lo1.max(lon);
            la0 = la0.min(lat);
            la1 = la1.max(lat);
        }
    }
    let cov_e7 = ((lo0 * 1e7).floor() as i64, (la0 * 1e7).floor() as i64, (lo1 * 1e7).ceil() as i64, (la1 * 1e7).ceil() as i64);
    Ok(Area { frame, requested: bbox, cx0, cy0, nx, ny, rect, cov_e7, extent: (lo0, lo1, la0, la1) })
}

/// What `gor-area plan` prints: JSON for machines and text for people. No network.
pub fn plan_report(area: &Area, cache: Option<&Cache>) -> (Value, String) {
    let tiles = area.dem_tiles();
    let bbox = area.osm_bbox();
    let area_km2 = bbox.area_km2();
    let classes: Vec<Value> = osm::CLASSES
        .iter()
        .map(|c| {
            let limit = if c.heavy { 40.0 } else { 150.0 };
            let tile_m = if c.heavy { 3000.0 } else { 6000.0 };
            let requests = if area_km2 > limit { bbox.tiles(tile_m).len() } else { 1 };
            let cached = cache.is_some_and(|k| k.osm_path(c.name).exists());
            json!({"class": c.name, "step": osm::step_of(c.name), "requests": requests, "cached": cached})
        })
        .collect();
    let dem: Vec<Value> = tiles
        .iter()
        .map(|t| {
            let cached = cache.is_some_and(|k| k.dem_path(t).exists());
            json!({"tile": t, "url": format!("{DEM_BASE_URL}{t}/{t}.tif"), "estimated_bytes": DEM_TILE_BYTES_ESTIMATE, "cached": cached})
        })
        .collect();
    let to_fetch_dem = dem.iter().filter(|d| d["cached"] == false).count() as u64;
    let osm_estimate = (area_km2 * 100_000.0) as u64;
    let (wk, hk) = area.size_m();
    let (w, s, e, n) = area.cov_e7;
    let report = json!({
        "covered_box_e7": {"west": w, "south": s, "east": e, "north": n},
        "origin_e7": {"lon": area.frame.origin_lon_e7, "lat": area.frame.origin_lat_e7},
        "chunks": {"x": area.nx, "y": area.ny, "total": area.chunk_count(), "cells_per_side": CELLS_PER_SIDE},
        "size_m": {"east": wk, "north": hk},
        "dem_tiles": dem,
        "osm_classes": classes,
        "estimated_download_bytes": to_fetch_dem * DEM_TILE_BYTES_ESTIMATE + osm_estimate,
        "estimate_note": "DEM about 32 MB per tile; OSM about 0.1 MB per km2 (several times more in dense cities)",
    });
    let mut text = format!(
        "Area plan\n  covers {:.5}..{:.5} E, {:.5}..{:.5} N ({} x {} chunks of 1.92 km = {:.2} x {:.2} km)\n  local frame origin lon {:.7}, lat {:.7} (x east, y north)\n  DEM tiles ({}):\n",
        w as f64 / 1e7, e as f64 / 1e7, s as f64 / 1e7, n as f64 / 1e7, area.nx, area.ny, wk as f64 / 1000.0, hk as f64 / 1000.0,
        area.frame.lon0(), area.frame.lat0(), tiles.len()
    );
    for d in &dem {
        text.push_str(&format!("    {} (about 32 MB){}\n", d["tile"].as_str().unwrap(), if d["cached"] == true { " [cached]" } else { "" }));
    }
    text.push_str("  Overpass classes (one combined query each, 90 s server timeout, mirrors in rotation):\n");
    for c in report["osm_classes"].as_array().unwrap() {
        text.push_str(&format!(
            "    {:<12} {} request(s){}\n",
            c["class"].as_str().unwrap(),
            c["requests"],
            if c["cached"] == true { " [cached]" } else { "" }
        ));
    }
    text.push_str(&format!(
        "  estimated download: about {:.0} MB ({})\n",
        report["estimated_download_bytes"].as_u64().unwrap() as f64 / 1e6,
        report["estimate_note"].as_str().unwrap()
    ));
    (report, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_and_bounds_are_enforced_with_clear_messages() {
        let e = check_bbox(30.0, 50.0, 30.5, 50.05).unwrap_err();
        assert!(e.message.contains("limit is 12 km"), "{e}");
        assert_eq!(e.exit_code(), 2);
        let e = check_bbox(30.0, 50.0, 30.001, 50.001).unwrap_err();
        assert!(e.message.contains("minimum is 1 km"), "{e}");
        let e = check_bbox(21.0, 50.0, 21.05, 50.05).unwrap_err();
        assert!(e.message.contains("not inside Ukraine"), "{e}");
        let e = check_bbox(30.0, 53.0, 30.05, 53.05).unwrap_err();
        assert!(e.message.contains("not inside Ukraine"), "{e}");
        assert!(check_bbox(30.1, 50.0, 30.0, 50.05).unwrap_err().message.contains("west < east"));
        assert!(check_bbox(f64::NAN, 50.0, 30.0, 50.05).is_err());
        for km in [1.0, 6.0, 12.0] {
            let (w, s, e, n) = bbox_from_centre(49.2, 28.5, km);
            check_bbox(w, s, e, n).unwrap_or_else(|e| panic!("{km} km: {e}"));
            let (wk, hk) = size_km(w, s, e, n);
            assert!((wk - km).abs() < 1e-9 && (hk - km).abs() < 1e-9);
        }
        let (w, s, e, n) = bbox_from_centre(49.2, 28.5, 12.5);
        assert!(check_bbox(w, s, e, n).is_err());
    }

    #[test]
    fn the_fastiv_box_is_three_by_three_chunks_from_the_south_west_corner() {
        let a = plan_area((29.877, 50.052, 29.9565, 50.1035), None).unwrap();
        assert_eq!((a.cx0, a.cy0, a.nx, a.ny), (0, 0, 3, 3));
        assert_eq!(a.frame.origin_lon_e7, 298_770_000);
        assert_eq!(a.frame.origin_lat_e7, 500_520_000);
        // The same covered box as the committed Python pack (within a few 1e-7 degrees).
        assert_eq!(a.cov_e7.0, 298_770_000);
        assert!((a.cov_e7.2 - 299_575_129).abs() <= 400 && (a.cov_e7.3 - 501_037_844).abs() <= 400, "{:?}", a.cov_e7);
        assert_eq!(a.dem_tiles(), vec!["Copernicus_DSM_COG_10_N50_00_E029_00_DEM".to_string()]);
    }

    #[test]
    fn a_box_across_a_degree_boundary_needs_two_or_four_tiles() {
        let a = plan_area((29.98, 49.98, 30.04, 50.02), None).unwrap();
        assert_eq!(a.dem_tiles().len(), 4, "{:?}", a.dem_tiles());
    }

    #[test]
    fn plan_report_lists_tiles_classes_and_marks_the_cache() {
        let a = plan_area((29.877, 50.052, 29.9565, 50.1035), None).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path());
        std::fs::create_dir_all(dir.path().join("osm")).unwrap();
        std::fs::write(cache.osm_path("towers"), b"{}").unwrap();
        let (v, text) = plan_report(&a, Some(&cache));
        assert_eq!(v["dem_tiles"].as_array().unwrap().len(), 1);
        assert_eq!(v["osm_classes"].as_array().unwrap().len(), 12, "8 pack classes and 4 map-layer classes");
        assert_eq!(v["osm_classes"][0]["cached"], true);
        assert_eq!(v["osm_classes"][1]["cached"], false);
        assert!(text.contains("N50_00_E029") && text.contains("buildings") && text.contains("[cached]"), "{text}");
    }
}
