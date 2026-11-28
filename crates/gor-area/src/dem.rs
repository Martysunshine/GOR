//! Copernicus DEM GLO-30: tile names, GeoTIFF reading, mosaicking across tile boundaries and
//! bilinear sampling at an arbitrary longitude/latitude.
//!
//! GLO-30 is a digital surface model: heights are metres above the EGM2008 geoid and include
//! vegetation and buildings. The tiles are 1 x 1 degree Cloud Optimized GeoTIFFs of float32 with
//! DEFLATE and the floating-point predictor, 1 arc-second apart in latitude and 1 to 10 arc-seconds
//! in longitude depending on latitude (1.5" at 50 N). The files are `PixelIsPoint`: pixel
//! `(c, r)` is a sample at `lon = x0 + c * dx` exactly, which this module turns into the
//! area convention (`left = x0 - dx / 2`) that the bilinear sampler uses.

use crate::error::AreaError;
use std::io::{Read, Seek};
use std::path::Path;
use tiff::decoder::{Decoder, DecodingResult};
use tiff::tags::Tag;

/// `Copernicus_DSM_COG_10_N50_00_E029_00_DEM`: the tile whose south-west corner is `(lat, lon)`.
pub fn tile_name(lat: i32, lon: i32) -> String {
    let ns = if lat >= 0 { 'N' } else { 'S' };
    let ew = if lon >= 0 { 'E' } else { 'W' };
    format!("Copernicus_DSM_COG_10_{ns}{:02}_00_{ew}{:03}_00_DEM", lat.abs(), lon.abs())
}

/// The short label used in progress details (`N50E029`).
pub fn short_name(name: &str) -> String {
    let parts: Vec<&str> = name.split('_').collect();
    if parts.len() >= 7 { format!("{}{}", parts[4], parts[6]) } else { name.to_string() }
}

/// Tiles needed for a lon/lat extent plus a 3 arc-second margin (neighbouring posts for bilinear
/// sampling), sorted and unique.
pub fn tiles_for_extent(lon_min: f64, lon_max: f64, lat_min: f64, lat_max: f64) -> Vec<String> {
    let m = 3.0 / 3600.0;
    let (lo0, lo1) = ((lon_min - m).floor() as i32, (lon_max + m).floor() as i32);
    let (la0, la1) = ((lat_min - m).floor() as i32, (lat_max + m).floor() as i32);
    let mut v = Vec::new();
    for la in la0..=la1 {
        for lo in lo0..=lo1 {
            v.push(tile_name(la, lo));
        }
    }
    v.sort();
    v.dedup();
    v
}

/// One DEM tile (or the loaded window of one).
#[derive(Clone, Debug)]
pub struct Tile {
    pub name: String,
    /// Full raster size in pixels.
    pub full_w: usize,
    pub full_h: usize,
    /// Area-convention west edge and north edge, degrees.
    pub left: f64,
    pub top: f64,
    /// Pixel size in degrees.
    pub dx: f64,
    pub dy: f64,
    /// Loaded window: pixel offset and size.
    pub ox: usize,
    pub oy: usize,
    pub w: usize,
    pub h: usize,
    pub data: Vec<f32>,
}

/// A lon/lat extent to load from a tile.
#[derive(Clone, Copy, Debug)]
pub struct Extent {
    pub lon_min: f64,
    pub lon_max: f64,
    pub lat_min: f64,
    pub lat_max: f64,
}

impl Tile {
    /// A tile holding its whole raster (tests and synthetic data).
    #[allow(clippy::too_many_arguments)]
    pub fn whole(name: &str, left: f64, top: f64, dx: f64, dy: f64, w: usize, h: usize, data: Vec<f32>) -> Tile {
        assert_eq!(data.len(), w * h, "tile data size");
        Tile { name: name.into(), full_w: w, full_h: h, left, top, dx, dy, ox: 0, oy: 0, w, h, data }
    }

    pub fn contains(&self, lon: f64, lat: f64) -> bool {
        lon >= self.left
            && lon < self.left + self.full_w as f64 * self.dx
            && lat <= self.top
            && lat > self.top - self.full_h as f64 * self.dy
    }

    /// Pixel value if `(c, r)` is inside the loaded window.
    fn px(&self, c: i64, r: i64) -> Option<f32> {
        let (c, r) = (c - self.ox as i64, r - self.oy as i64);
        if c < 0 || r < 0 || c >= self.w as i64 || r >= self.h as i64 {
            None
        } else {
            Some(self.data[r as usize * self.w + c as usize])
        }
    }

    /// Read a GeoTIFF, decoding only the chunks that touch `extent` (plus a few pixels of margin).
    pub fn from_geotiff<R: Read + Seek>(name: &str, reader: R, extent: Option<Extent>) -> Result<Tile, String> {
        let err = |e: tiff::TiffError| format!("{name}: cannot read GeoTIFF: {e}");
        let mut dec = Decoder::new(reader).map_err(err)?;
        let (w, h) = dec.dimensions().map_err(err)?;
        let (w, h) = (w as usize, h as usize);
        let scale = dec.get_tag_f64_vec(Tag::ModelPixelScaleTag).map_err(err)?;
        let tie = dec.get_tag_f64_vec(Tag::ModelTiepointTag).map_err(err)?;
        if scale.len() < 2 || tie.len() < 6 {
            return Err(format!("{name}: GeoTIFF has no usable pixel scale / tiepoint"));
        }
        let (dx, dy) = (scale[0], scale[1]);
        let mut left = tie[3] - tie[0] * dx;
        let mut top = tie[4] + tie[1] * dy;
        // GeoKey 1025 (GTRasterTypeGeoKey): 1 = PixelIsArea, 2 = PixelIsPoint.
        let point = dec
            .get_tag_u32_vec(Tag::GeoKeyDirectoryTag)
            .ok()
            .is_some_and(|k| k.chunks(4).skip(1).any(|e| e.len() == 4 && e[0] == 1025 && e[3] == 2));
        if point {
            left -= dx / 2.0;
            top += dy / 2.0;
        }
        // Window in pixels.
        let (c0, c1, r0, r1) = match extent {
            None => (0usize, w, 0usize, h),
            Some(e) => {
                let m = 3i64;
                let c0 = (((e.lon_min - left) / dx).floor() as i64 - m).clamp(0, w as i64) as usize;
                let c1 = (((e.lon_max - left) / dx).ceil() as i64 + m + 1).clamp(0, w as i64) as usize;
                let r0 = (((top - e.lat_max) / dy).floor() as i64 - m).clamp(0, h as i64) as usize;
                let r1 = (((top - e.lat_min) / dy).ceil() as i64 + m + 1).clamp(0, h as i64) as usize;
                (c0, c1, r0, r1)
            }
        };
        if c1 <= c0 || r1 <= r0 {
            return Err(format!("{name}: the requested extent is outside this tile"));
        }
        let (ww, wh) = (c1 - c0, r1 - r0);
        let mut data = vec![f32::NAN; ww * wh];
        let (cw, ch) = dec.chunk_dimensions();
        let (cw, ch) = (cw as usize, ch as usize);
        let across = w.div_ceil(cw);
        let (tx0, tx1, ty0, ty1) = (c0 / cw, (c1 - 1) / cw, r0 / ch, (r1 - 1) / ch);
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let idx = (ty * across + tx) as u32;
                let (dw, dh) = dec.chunk_data_dimensions(idx);
                let (dw, dh) = (dw as usize, dh as usize);
                let chunk = dec.read_chunk(idx).map_err(err)?;
                let DecodingResult::F32(v) = chunk else {
                    return Err(format!("{name}: expected float32 samples"));
                };
                // The buffer is either the clipped data or the padded chunk.
                let stride = if v.len() == dw * dh { dw } else if v.len() == cw * ch { cw } else {
                    return Err(format!("{name}: unexpected chunk size {}", v.len()));
                };
                for rr in 0..dh {
                    let gr = ty * ch + rr;
                    if gr < r0 || gr >= r1 {
                        continue;
                    }
                    for cc in 0..dw {
                        let gc = tx * cw + cc;
                        if gc < c0 || gc >= c1 {
                            continue;
                        }
                        data[(gr - r0) * ww + (gc - c0)] = v[rr * stride + cc];
                    }
                }
            }
        }
        Ok(Tile { name: name.into(), full_w: w, full_h: h, left, top, dx, dy, ox: c0, oy: r0, w: ww, h: wh, data })
    }

    pub fn from_file(name: &str, path: &Path, extent: Option<Extent>) -> Result<Tile, AreaError> {
        let f = std::fs::File::open(path).map_err(|e| AreaError::io("dem", "cannot open", path, &e))?;
        Tile::from_geotiff(name, std::io::BufReader::new(f), extent).map_err(|m| {
            AreaError::new("dem", m, format!("delete {} so it is downloaded again", path.display()))
        })
    }
}

/// Several tiles sampled as one surface.
#[derive(Clone, Debug, Default)]
pub struct Dem {
    pub tiles: Vec<Tile>,
}

impl Dem {
    pub fn new(tiles: Vec<Tile>) -> Dem {
        Dem { tiles }
    }

    fn tile_at(&self, lon: f64, lat: f64) -> Option<&Tile> {
        self.tiles.iter().find(|t| t.contains(lon, lat))
    }

    /// A pixel of `t` (possibly just outside it): from `t`, else from the neighbouring tile that
    /// covers the same place (nearest post), else the closest loaded post of `t`.
    fn pixel(&self, t: &Tile, c: i64, r: i64) -> f64 {
        if let Some(v) = t.px(c, r) {
            return f64::from(v);
        }
        let lon = t.left + (c as f64 + 0.5) * t.dx;
        let lat = t.top - (r as f64 + 0.5) * t.dy;
        for o in &self.tiles {
            if o.name != t.name && o.contains(lon, lat) {
                let oc = ((lon - o.left) / o.dx).floor() as i64;
                let or = ((o.top - lat) / o.dy).floor() as i64;
                if let Some(v) = o.px(oc, or) {
                    return f64::from(v);
                }
            }
        }
        let cc = c.clamp(t.ox as i64, (t.ox + t.w) as i64 - 1);
        let rr = r.clamp(t.oy as i64, (t.oy + t.h) as i64 - 1);
        f64::from(t.px(cc, rr).unwrap_or(f32::NAN))
    }

    /// Bilinear height in metres at `(lon, lat)`; an error names the missing tile.
    pub fn sample(&self, lon: f64, lat: f64) -> Result<f64, AreaError> {
        let Some(t) = self.tile_at(lon, lat) else {
            let name = tile_name(lat.floor() as i32, lon.floor() as i32);
            return Err(AreaError::new(
                "dem",
                format!("no loaded DEM tile covers lon {lon:.5}, lat {lat:.5} (expected tile {name})"),
                "choose an area on land inside the downloaded tiles",
            ));
        };
        let colf = (lon - t.left) / t.dx - 0.5;
        let rowf = (t.top - lat) / t.dy - 0.5;
        let (c0, r0) = (colf.floor() as i64, rowf.floor() as i64);
        let (fc, fr) = (colf - c0 as f64, rowf - r0 as f64);
        let a = self.pixel(t, c0, r0);
        let b = self.pixel(t, c0 + 1, r0);
        let c = self.pixel(t, c0, r0 + 1);
        let d = self.pixel(t, c0 + 1, r0 + 1);
        let v = (a * (1.0 - fc) + b * fc) * (1.0 - fr) + (c * (1.0 - fc) + d * fc) * fr;
        if !v.is_finite() {
            return Err(AreaError::new(
                "dem",
                format!("the DEM has no data at lon {lon:.5}, lat {lat:.5}"),
                "choose another area (open sea has no elevation data)",
            ));
        }
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use tiff::encoder::{TiffEncoder, colortype};

    #[test]
    fn names() {
        assert_eq!(tile_name(50, 29), "Copernicus_DSM_COG_10_N50_00_E029_00_DEM");
        assert_eq!(tile_name(-3, -7), "Copernicus_DSM_COG_10_S03_00_W007_00_DEM");
        assert_eq!(short_name(&tile_name(50, 29)), "N50E029");
    }

    #[test]
    fn extent_across_boundaries_lists_all_tiles() {
        let t = tiles_for_extent(29.99, 30.01, 49.99, 50.01);
        assert_eq!(t.len(), 4, "{t:?}");
        assert!(t.contains(&tile_name(49, 29)) && t.contains(&tile_name(50, 30)));
        // Inside one tile but within 3 arc-seconds of an edge still lists the neighbour.
        assert_eq!(tiles_for_extent(29.5, 29.9996, 50.5, 50.6).len(), 2);
        assert_eq!(tiles_for_extent(29.5, 29.7, 50.5, 50.6).len(), 1);
    }

    /// A smooth surface `h(lon, lat) = 100 + 2000 * (lon - 29) + 3000 * (lat - 50)` sampled at post centres.
    fn plane(lon: f64, lat: f64) -> f32 {
        (100.0 + 2000.0 * (lon - 29.0) + 3000.0 * (lat - 50.0)) as f32
    }

    /// Tile of `n x n` posts covering `[lon0, lon0+1) x (lat0-1, lat0]`... built as the 1-degree tile with SW corner `(lat, lon)`.
    fn plane_tile(lat: i32, lon: i32, n: usize, nx: usize) -> Tile {
        let (dx, dy) = (1.0 / nx as f64, 1.0 / n as f64);
        let left = f64::from(lon) - dx / 2.0;
        let top = f64::from(lat) + 1.0 + dy / 2.0;
        let mut data = Vec::new();
        for r in 0..n {
            for c in 0..nx {
                data.push(plane(left + (c as f64 + 0.5) * dx, top - (r as f64 + 0.5) * dy));
            }
        }
        Tile::whole(&tile_name(lat, lon), left, top, dx, dy, nx, n, data)
    }

    #[test]
    fn bilinear_reproduces_a_plane_inside_a_tile() {
        let dem = Dem::new(vec![plane_tile(50, 29, 360, 240)]);
        for (lon, lat) in [(29.3, 50.4), (29.0021, 50.9987), (29.9, 50.1)] {
            let h = dem.sample(lon, lat).unwrap();
            assert!((h - f64::from(plane(lon, lat))).abs() < 0.01, "({lon},{lat}): {h}");
        }
    }

    #[test]
    fn mosaic_across_a_one_degree_boundary_is_seamless_even_with_different_post_spacing() {
        // Tile N49 has 1" posts in longitude (nx 360) and N50 has 1.5" (nx 240), like the real data.
        let dem = Dem::new(vec![plane_tile(49, 29, 360, 360), plane_tile(50, 29, 360, 240)]);
        // Walk across lat = 50.0 and lon = 29.0 -> 30.0 boundaries: the plane must be reproduced everywhere.
        let mut worst: f64 = 0.0;
        for i in 0..=200 {
            let lat = 49.99 + 0.02 * f64::from(i) / 200.0;
            let h = dem.sample(29.4, lat).unwrap();
            worst = worst.max((h - f64::from(plane(29.4, lat))).abs());
        }
        assert!(worst < 6.0, "worst deviation across the boundary {worst} m (nearest-post cross-tile fetch)");
        let two = Dem::new(vec![plane_tile(50, 29, 360, 360), plane_tile(50, 30, 360, 360)]);
        let mut worst: f64 = 0.0;
        for i in 0..=200 {
            let lon = 29.99 + 0.02 * f64::from(i) / 200.0;
            let h = two.sample(lon, 50.3).unwrap();
            worst = worst.max((h - f64::from(plane(lon, 50.3))).abs());
        }
        assert!(worst < 6.0, "worst deviation across the lon boundary {worst} m");
        // A point in no tile is reported with the tile that would be needed.
        let e = two.sample(31.5, 50.3).unwrap_err();
        assert!(e.message.contains("N50_00_E031"), "{e}");
    }

    #[test]
    fn missing_data_is_an_error_not_a_zero() {
        let mut t = plane_tile(50, 29, 36, 36);
        t.data[10 * 36 + 10] = f32::NAN;
        let dem = Dem::new(vec![t]);
        let lon = 29.0 + 10.5 / 36.0;
        let lat = 51.0 + 0.5 / 36.0 - 10.5 / 36.0;
        assert!(dem.sample(lon, lat).is_err());
    }

    /// Encode a tiny PixelIsPoint GeoTIFF (strips) and read it back through the real decoder.
    #[test]
    fn geotiff_round_trip_pixel_is_point() {
        let (w, h) = (24u32, 36u32);
        let mut data = Vec::new();
        for r in 0..h {
            for c in 0..w {
                data.push(100.0 + c as f32 + 10.0 * r as f32);
            }
        }
        let mut buf = Cursor::new(Vec::new());
        {
            let mut enc = TiffEncoder::new(&mut buf).unwrap();
            let mut img = enc.new_image::<colortype::Gray32Float>(w, h).unwrap();
            img.encoder().write_tag(Tag::ModelPixelScaleTag, &[1.0 / 24.0, 1.0 / 36.0, 0.0][..]).unwrap();
            img.encoder().write_tag(Tag::ModelTiepointTag, &[0.0, 0.0, 0.0, 29.0, 51.0, 0.0][..]).unwrap();
            img.encoder()
                .write_tag(Tag::GeoKeyDirectoryTag, &[1u16, 1, 0, 1, 1025, 0, 1, 2][..])
                .unwrap();
            img.write_data(&data).unwrap();
        }
        buf.set_position(0);
        let t = Tile::from_geotiff("t", buf.clone(), None).unwrap();
        assert_eq!((t.full_w, t.full_h), (24, 36));
        assert!((t.left - (29.0 - 1.0 / 48.0)).abs() < 1e-12 && (t.top - (51.0 + 1.0 / 72.0)).abs() < 1e-12);
        let dem = Dem::new(vec![t]);
        // Post (c=5, r=7) is at lon 29 + 5/24, lat 51 - 7/36 and has value 100 + 5 + 70.
        let v = dem.sample(29.0 + 5.0 / 24.0, 51.0 - 7.0 / 36.0).unwrap();
        assert!((v - 175.0).abs() < 1e-3, "{v}");
        // A windowed read gives the same value.
        let ext = Extent { lon_min: 29.15, lon_max: 29.3, lat_min: 50.75, lat_max: 50.9 };
        let tw = Tile::from_geotiff("t", buf, Some(ext)).unwrap();
        assert!(tw.w < 24 && tw.h < 36);
        let v2 = Dem::new(vec![tw]).sample(29.0 + 5.0 / 24.0, 51.0 - 7.0 / 36.0).unwrap();
        assert!((v2 - 175.0).abs() < 1e-3, "{v2}");
    }
}
