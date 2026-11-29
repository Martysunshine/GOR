//! Satellite imagery of a real-terrain pack: one true-colour photograph
//! resampled onto the pack's own grid.
//!
//! Display and 3D only, like [`crate::layers::MapLayers`]: not editable, not
//! simulated and not part of the state hash
//! ([`crate::world::World::state_hash`]); the pack's content hash already
//! covers the two files it comes from ([`crate::pack::IMAGERY_PNG_ASSET_PATH`]
//! holds the pixels, [`crate::pack::IMAGERY_JSON_ASSET_PATH`] the
//! [`ImageryInfo`]). This crate does no PNG decoding; the exercise loader does.
//!
//! Pixel `(col, row)` covers the cell whose centre is
//! `x = bounds.min.x_mm + (col + 0.5) * dx`, `y = bounds.max.y_mm - (row + 0.5) * dy`
//! with `dx = bounds.width_mm() / width_px` and `dy = bounds.height_mm() / height_px`:
//! row 0 is the **north** edge, like every image file.

use crate::geom::{PointMm, RectMm};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Largest image a pack may hold, in pixels (a 12 km field at 10 m/px is 1.44 million).
pub const MAX_IMAGERY_PIXELS: u64 = 4096 * 4096;

/// Where an image came from. Shown beside it and in the attribution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageryMeta {
    /// The product, e.g. "Sentinel-2 L2A true colour (TCI, 10 m), ...".
    pub source: String,
    /// The scene (STAC item) id, e.g. "S2B_36UYA_20250817_0_L2A".
    pub scene_id: String,
    /// Acquisition date, ISO `YYYY-MM-DD` (UTC).
    pub acquired: String,
    /// Scene cloud cover reported by the provider, whole percent (0..=100).
    pub cloud_cover_pct: u32,
    /// Ground size of one pixel of this image, millimetres (10 m = 10_000).
    pub gsd_mm: u32,
}

impl ImageryMeta {
    /// The credit line Copernicus asks for: "Contains modified Copernicus Sentinel data <year>".
    pub fn attribution(&self) -> String {
        // User-supplied imagery (`gor-area imagery --file`) carries its own credit in `source`.
        if self.source.starts_with(USER_SUPPLIED_PREFIX) {
            return self.source.clone();
        }
        format!("Contains modified Copernicus Sentinel data {}", self.acquired.get(..4).unwrap_or("(unknown year)"))
    }
}

/// `ImageryMeta::source` of imagery the user supplied (not Copernicus data); its credit is the source text.
pub const USER_SUPPLIED_PREFIX: &str = "User-supplied imagery";

/// `imagery.json` of a pack: the image's place, size and provenance (the pixels are in `imagery.png`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageryInfo {
    pub bounds: RectMm,
    pub width_px: u32,
    pub height_px: u32,
    pub meta: ImageryMeta,
}

/// A true-colour image over (part of) the terrain.
#[derive(Clone, PartialEq, Eq)]
pub struct Imagery {
    /// The rectangle the image covers, exercise millimetres.
    pub bounds: RectMm,
    pub width_px: u32,
    pub height_px: u32,
    /// Row-major, north row first, 3 bytes (R, G, B) per pixel.
    pub rgb: Vec<u8>,
    pub meta: ImageryMeta,
}

impl fmt::Debug for Imagery {
    /// The pixel buffer is summarised: a world holding an image stays readable in test output.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Imagery")
            .field("bounds", &self.bounds)
            .field("width_px", &self.width_px)
            .field("height_px", &self.height_px)
            .field("rgb", &format_args!("[{} bytes]", self.rgb.len()))
            .field("meta", &self.meta)
            .finish()
    }
}

/// What is wrong with an image.
#[derive(Debug, thiserror::Error, PartialEq, Eq, Clone)]
pub enum ImageryError {
    #[error("the image is {width_px} x {height_px} pixels; both sides must be at least 1 and the total at most {max}")]
    BadSize { width_px: u32, height_px: u32, max: u64 },
    #[error("the pixel buffer holds {actual} bytes; {width_px} x {height_px} RGB pixels need {expected}")]
    BufferSize { width_px: u32, height_px: u32, expected: u64, actual: u64 },
    #[error(
        "the image bounds ({}..{} mm east, {}..{} mm north) are empty",
        .bounds.min.x_mm, .bounds.max.x_mm, .bounds.min.y_mm, .bounds.max.y_mm
    )]
    EmptyBounds { bounds: RectMm },
    #[error(
        "the image covers {}..{} mm east, {}..{} mm north, which is not inside the terrain ({}..{} mm east, {}..{} mm north)",
        .image.min.x_mm, .image.max.x_mm, .image.min.y_mm, .image.max.y_mm,
        .terrain.min.x_mm, .terrain.max.x_mm, .terrain.min.y_mm, .terrain.max.y_mm
    )]
    OutsideTerrain { image: RectMm, terrain: RectMm },
    #[error("meta.{field} is not valid: {detail}")]
    BadMeta { field: &'static str, detail: String },
}

fn is_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
        && matches!(s[5..7].parse::<u32>(), Ok(1..=12))
        && matches!(s[8..10].parse::<u32>(), Ok(1..=31))
}

impl ImageryMeta {
    /// Non-empty source and scene id, an ISO date, cloud cover 0..=100, a positive pixel size.
    pub fn validate(&self) -> Result<(), ImageryError> {
        let bad = |field, detail: &str| Err(ImageryError::BadMeta { field, detail: detail.to_string() });
        if self.source.trim().is_empty() {
            return bad("source", "it is empty");
        }
        if self.scene_id.trim().is_empty() {
            return bad("scene_id", "it is empty");
        }
        if !is_iso_date(&self.acquired) {
            return Err(ImageryError::BadMeta { field: "acquired", detail: format!("'{}' is not a YYYY-MM-DD date", self.acquired) });
        }
        if self.cloud_cover_pct > 100 {
            return Err(ImageryError::BadMeta { field: "cloud_cover_pct", detail: format!("{} is above 100", self.cloud_cover_pct) });
        }
        if self.gsd_mm == 0 {
            return bad("gsd_mm", "it is 0");
        }
        Ok(())
    }
}

impl ImageryInfo {
    /// The size, the bounds (non-empty and inside `terrain`, inclusive of its far edges) and the meta.
    pub fn validate(&self, terrain: RectMm) -> Result<(), ImageryError> {
        let (w, h) = (self.width_px, self.height_px);
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_IMAGERY_PIXELS {
            return Err(ImageryError::BadSize { width_px: w, height_px: h, max: MAX_IMAGERY_PIXELS });
        }
        let b = self.bounds;
        if b.max.x_mm <= b.min.x_mm || b.max.y_mm <= b.min.y_mm {
            return Err(ImageryError::EmptyBounds { bounds: b });
        }
        if b.min.x_mm < terrain.min.x_mm || b.min.y_mm < terrain.min.y_mm || b.max.x_mm > terrain.max.x_mm || b.max.y_mm > terrain.max.y_mm {
            return Err(ImageryError::OutsideTerrain { image: b, terrain });
        }
        self.meta.validate()
    }
}

impl Imagery {
    /// An image from its `imagery.json` description and its pixels (not validated; see [`Imagery::validate`]).
    pub fn from_info(info: ImageryInfo, rgb: Vec<u8>) -> Imagery {
        Imagery { bounds: info.bounds, width_px: info.width_px, height_px: info.height_px, rgb, meta: info.meta }
    }

    /// The `imagery.json` description of this image.
    pub fn info(&self) -> ImageryInfo {
        ImageryInfo { bounds: self.bounds, width_px: self.width_px, height_px: self.height_px, meta: self.meta.clone() }
    }

    /// Check the size, the buffer length, the bounds (non-empty and inside `bounds`, the terrain rectangle,
    /// inclusive of its far edges) and the meta. The first problem found is returned.
    pub fn validate(&self, bounds: RectMm) -> Result<(), ImageryError> {
        self.info().validate(bounds)?;
        let expected = u64::from(self.width_px) * u64::from(self.height_px) * 3;
        if self.rgb.len() as u64 != expected {
            return Err(ImageryError::BufferSize {
                width_px: self.width_px,
                height_px: self.height_px,
                expected,
                actual: self.rgb.len() as u64,
            });
        }
        Ok(())
    }

    /// Centre of pixel `(col, row)` in exercise millimetres, rounded to the nearest millimetre
    /// (`None` outside the image).
    pub fn pixel_center_mm(&self, col: u32, row: u32) -> Option<PointMm> {
        if col >= self.width_px || row >= self.height_px {
            return None;
        }
        let along = |k: u32, n: u32, span: i64| -> i64 {
            // (k + 0.5) * span / n, rounded half up, in integers.
            let num = (2 * i128::from(k) + 1) * i128::from(span);
            let den = 2 * i128::from(n);
            ((2 * num + den) / (2 * den)) as i64
        };
        Some(PointMm::new(
            self.bounds.min.x_mm + along(col, self.width_px, self.bounds.width_mm()),
            self.bounds.max.y_mm - along(row, self.height_px, self.bounds.height_mm()),
        ))
    }

    /// The pixel `(col, row)` whose cell holds `p` (west and south edges inclusive, east and north exclusive,
    /// like [`RectMm::contains`]); `None` outside the image.
    pub fn pixel_at(&self, p: PointMm) -> Option<(u32, u32)> {
        if !self.bounds.contains(p) || self.width_px == 0 || self.height_px == 0 {
            return None;
        }
        let (w, h) = (self.bounds.width_mm(), self.bounds.height_mm());
        let col = i128::from(p.x_mm - self.bounds.min.x_mm) * i128::from(self.width_px) / i128::from(w);
        // `max.y` is exclusive: a point just below it is in row 0.
        let row = i128::from(self.bounds.max.y_mm - 1 - p.y_mm) * i128::from(self.height_px) / i128::from(h);
        Some((col as u32, row as u32))
    }

    /// The colour of pixel `(col, row)`, if it is inside the image and the buffer.
    pub fn rgb_at(&self, col: u32, row: u32) -> Option<[u8; 3]> {
        if col >= self.width_px || row >= self.height_px {
            return None;
        }
        let i = (row as usize * self.width_px as usize + col as usize) * 3;
        self.rgb.get(i..i + 3).map(|p| [p[0], p[1], p[2]])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canon::to_canonical_bytes;

    fn terrain() -> RectMm {
        RectMm { min: PointMm::new(0, -1_920_000), max: PointMm::from_m(3840, 1920) }
    }

    fn meta() -> ImageryMeta {
        ImageryMeta {
            source: "Sentinel-2 L2A true colour (TCI, 10 m)".into(),
            scene_id: "S2B_36UYA_20250817_0_L2A".into(),
            acquired: "2025-08-17".into(),
            cloud_cover_pct: 3,
            gsd_mm: 10_000,
        }
    }

    /// 384 x 384 px at 10 m over the whole terrain, colour = (col % 256, row % 256, 7).
    fn image() -> Imagery {
        let (w, h) = (384u32, 384u32);
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        for row in 0..h {
            for col in 0..w {
                rgb.extend_from_slice(&[(col % 256) as u8, (row % 256) as u8, 7]);
            }
        }
        Imagery { bounds: terrain(), width_px: w, height_px: h, rgb, meta: meta() }
    }

    #[test]
    fn a_good_image_validates_and_maps_pixels_to_millimetres_and_back() {
        let im = image();
        im.validate(terrain()).unwrap();
        // Pixel (0, 0) is the north-west cell: its centre is 5 m in from the west and north edges.
        assert_eq!(im.pixel_center_mm(0, 0), Some(PointMm::new(5_000, 1_915_000)));
        assert_eq!(im.pixel_center_mm(383, 383), Some(PointMm::new(3_835_000, -1_915_000)));
        assert_eq!(im.pixel_center_mm(384, 0), None);
        for (col, row) in [(0, 0), (17, 200), (383, 383), (250, 3)] {
            let c = im.pixel_center_mm(col, row).unwrap();
            assert_eq!(im.pixel_at(c), Some((col, row)));
        }
        // Edges: west/south inclusive, east/north exclusive.
        assert_eq!(im.pixel_at(PointMm::new(0, -1_920_000)), Some((0, 383)));
        assert_eq!(im.pixel_at(PointMm::new(3_839_999, 1_919_999)), Some((383, 0)));
        assert_eq!(im.pixel_at(PointMm::new(3_840_000, 0)), None);
        assert_eq!(im.pixel_at(PointMm::new(0, 1_920_000)), None);
        assert_eq!(im.rgb_at(300, 2), Some([44, 2, 7]));
        assert_eq!(im.rgb_at(0, 384), None);
        assert_eq!(im.meta.attribution(), "Contains modified Copernicus Sentinel data 2025");
        let dbg = format!("{im:?}");
        assert!(dbg.contains("[442368 bytes]") && dbg.len() < 600, "{dbg}");
    }

    #[test]
    fn the_info_round_trips_through_the_canonical_writer() {
        let info = image().info();
        let bytes = to_canonical_bytes(&info).expect("integer-only");
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(text.starts_with("{\"bounds\":{\"max\":{\"x_mm\":3840000,\"y_mm\":1920000}"), "{text}");
        assert!(text.contains("\"meta\":{\"acquired\":\"2025-08-17\",\"cloud_cover_pct\":3,\"gsd_mm\":10000,"), "{text}");
        let back: ImageryInfo = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back, info);
        assert_eq!(Imagery::from_info(back, image().rgb), image());
    }

    #[test]
    fn every_problem_is_reported() {
        let check = |f: &dyn Fn(&mut Imagery)| {
            let mut im = image();
            f(&mut im);
            im.validate(terrain()).unwrap_err()
        };
        assert!(matches!(check(&|i| i.width_px = 0), ImageryError::BadSize { width_px: 0, .. }));
        assert!(matches!(check(&|i| { i.width_px = 5000; i.height_px = 5000 }), ImageryError::BadSize { .. }));
        let e = check(&|i| { i.rgb.pop(); });
        assert!(matches!(e, ImageryError::BufferSize { expected: 442_368, actual: 442_367, .. }), "{e}");
        assert!(matches!(check(&|i| i.bounds.max.x_mm = i.bounds.min.x_mm), ImageryError::EmptyBounds { .. }));
        let e = check(&|i| i.bounds.max.y_mm += 1);
        assert!(matches!(e, ImageryError::OutsideTerrain { .. }), "{e}");
        assert!(e.to_string().contains("not inside the terrain"), "{e}");
        // A smaller image inside the terrain is fine.
        let mut inner = image();
        inner.bounds = RectMm { min: PointMm::from_m(100, 100), max: PointMm::from_m(3740, 1900) };
        inner.validate(terrain()).unwrap();
        let e = check(&|i| i.meta.acquired = "2025-13-01".into());
        assert!(matches!(&e, ImageryError::BadMeta { field: "acquired", .. }), "{e}");
        assert!(matches!(check(&|i| i.meta.acquired = "20250817".into()), ImageryError::BadMeta { field: "acquired", .. }));
        assert!(matches!(check(&|i| i.meta.cloud_cover_pct = 101), ImageryError::BadMeta { field: "cloud_cover_pct", .. }));
        assert!(matches!(check(&|i| i.meta.gsd_mm = 0), ImageryError::BadMeta { field: "gsd_mm", .. }));
        assert!(matches!(check(&|i| i.meta.scene_id = " ".into()), ImageryError::BadMeta { field: "scene_id", .. }));
        assert!(matches!(check(&|i| i.meta.source.clear()), ImageryError::BadMeta { field: "source", .. }));
    }
}
