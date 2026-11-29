//! Raster processing shared by the Sentinel-2 composite ([`crate::imagery`]) and user-supplied imagery
//! ([`crate::userimagery`]): the georeferencing of a GeoTIFF and windowed, block-averaged reading of it, the map
//! projections a source may use, inverse-mapped resampling onto the pack grid (bilinear or Lanczos-3), the per-pixel
//! median composite with Sentinel-2 scene-classification masking, the true-colour stretch and the unsharp mask.
//!
//! Nothing here invents detail: resampling interpolates the source samples, the stretch, gamma and saturation are
//! global tone curves, and the unsharp mask only raises the contrast of edges already in the image.

use crate::imagery::Utm;
use crate::proj::Frame;
use gor_core::geom::RectMm;
use std::io::{Read, Seek};
use tiff::ColorType;
use tiff::decoder::{ChunkType, Decoder, DecodingResult};
use tiff::tags::Tag;

/// Output pixels between exactly projected grid nodes (the projection is interpolated in between; the mapping
/// is smooth to far below a millimetre over a few tens of metres).
const NODE_STEP: usize = 8;

// ---------------------------------------------------------------------------------------------------------------
// Map projections of a source image
// ---------------------------------------------------------------------------------------------------------------

/// Radius of the Web Mercator sphere (EPSG:3857), metres.
pub const WEB_MERCATOR_R: f64 = 6_378_137.0;

/// The coordinate reference system of a source image: a WGS84 UTM zone, WGS84 longitude/latitude or Web Mercator.
#[derive(Clone, Debug)]
pub enum Crs {
    Utm(Box<Utm>),
    Wgs84,
    WebMercator,
}

/// The EPSG codes accepted for a source image, for messages.
pub const SUPPORTED_EPSG: &str = "EPSG:32601-32660 / 32701-32760 (WGS84 UTM), EPSG:4326 (WGS84 longitude/latitude) or EPSG:3857 (Web Mercator)";

impl Crs {
    pub fn from_epsg(epsg: u32) -> Option<Crs> {
        match epsg {
            4326 => Some(Crs::Wgs84),
            3857 => Some(Crs::WebMercator),
            _ => Utm::from_epsg(epsg).map(|u| Crs::Utm(Box::new(u))),
        }
    }
    pub fn epsg(&self) -> u32 {
        match self {
            Crs::Utm(u) => u.epsg,
            Crs::Wgs84 => 4326,
            Crs::WebMercator => 3857,
        }
    }
    pub fn name(&self) -> String {
        match self {
            Crs::Utm(u) => u.name(),
            Crs::Wgs84 => "WGS84 longitude/latitude (EPSG:4326)".into(),
            Crs::WebMercator => "Web Mercator (EPSG:3857)".into(),
        }
    }
    /// Map coordinates of a WGS84 point: UTM or Web Mercator metres, or degrees.
    pub fn forward(&self, lon: f64, lat: f64) -> (f64, f64) {
        match self {
            Crs::Utm(u) => u.forward(lon, lat),
            Crs::Wgs84 => (lon, lat),
            Crs::WebMercator => {
                (WEB_MERCATOR_R * lon.to_radians(), WEB_MERCATOR_R * (std::f64::consts::FRAC_PI_4 + lat.to_radians() / 2.0).tan().ln())
            }
        }
    }
    pub fn inverse(&self, x: f64, y: f64) -> (f64, f64) {
        match self {
            Crs::Utm(u) => u.inverse(x, y),
            Crs::Wgs84 => (x, y),
            Crs::WebMercator => ((x / WEB_MERCATOR_R).to_degrees(), (2.0 * (y / WEB_MERCATOR_R).exp().atan() - std::f64::consts::FRAC_PI_2).to_degrees()),
        }
    }
    /// Ground metres per map unit at latitude `lat`, east and north.
    pub fn metres_per_unit(&self, lat: f64) -> (f64, f64) {
        let phi = lat.to_radians();
        match self {
            Crs::Utm(_) => (1.0, 1.0),
            // WGS84 lengths of a degree.
            Crs::Wgs84 => (111_412.84 * phi.cos() - 93.5 * (3.0 * phi).cos(), 111_132.954 - 559.822 * (2.0 * phi).cos() + 1.175 * (4.0 * phi).cos()),
            Crs::WebMercator => (phi.cos(), phi.cos()),
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// GeoTIFF: georeferencing, chunk table and block-averaged windows
// ---------------------------------------------------------------------------------------------------------------

/// The sample layout of an image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Samples {
    Gray8,
    Gray16,
    Rgb8,
    Rgba8,
}

impl Samples {
    pub fn per_pixel(self) -> usize {
        match self {
            Samples::Gray8 | Samples::Gray16 => 1,
            Samples::Rgb8 => 3,
            Samples::Rgba8 => 4,
        }
    }
    /// Colour channels kept by [`read_block`] (alpha only decides validity).
    pub fn channels(self) -> usize {
        if self.per_pixel() >= 3 { 3 } else { 1 }
    }
    pub fn describe(self) -> &'static str {
        match self {
            Samples::Gray8 => "8-bit single band",
            Samples::Gray16 => "16-bit single band",
            Samples::Rgb8 => "8-bit RGB",
            Samples::Rgba8 => "8-bit RGBA",
        }
    }
}

/// The full-resolution image of a GeoTIFF and where it lies (area convention: `left`/`top` are pixel edges, in map
/// units of the file's CRS).
#[derive(Clone, Debug, PartialEq)]
pub struct GeoImage {
    pub width: u32,
    pub height: u32,
    pub left: f64,
    pub top: f64,
    pub dx: f64,
    pub dy: f64,
    /// The EPSG code the GeoKeys state (`ProjectedCSTypeGeoKey` for a projected file, `GeographicTypeGeoKey` for a
    /// geographic one); `None` when absent or user-defined.
    pub epsg: Option<u32>,
    /// The raw CRS GeoKeys, for messages.
    pub crs_keys: String,
    pub samples: Samples,
    /// `GDAL_NODATA`, when the file states it.
    pub nodata: Option<f64>,
}

impl GeoImage {
    /// Same raster grid (size, origin, pixel size and EPSG).
    pub fn same_grid(&self, o: &GeoImage) -> bool {
        self.width == o.width && self.height == o.height && self.epsg == o.epsg && [self.left - o.left, self.top - o.top, self.dx - o.dx, self.dy - o.dy].iter().all(|d| d.abs() < 1e-6)
    }
    /// The fractional full-resolution position (centre convention: pixel `c` has its centre at `c`) of a WGS84 point.
    pub fn position(&self, crs: &Crs, lon: f64, lat: f64) -> (f64, f64) {
        let (x, y) = crs.forward(lon, lat);
        ((x - self.left) / self.dx - 0.5, (self.top - y) / self.dy - 0.5)
    }
}

/// Read the georeferencing of the first (full-resolution) image: 8-bit RGB/RGBA or 8/16-bit single band, unsigned
/// samples, pixel-interleaved, north up (pixel scale and tiepoint; a rotated `ModelTransformation` is refused).
pub fn geo_image<R: Read + Seek>(dec: &mut Decoder<R>) -> Result<GeoImage, String> {
    let err = |e: tiff::TiffError| format!("cannot read the GeoTIFF: {e}");
    let (width, height) = dec.dimensions().map_err(err)?;
    let samples = match dec.colortype().map_err(err)? {
        ColorType::Gray(8) => Samples::Gray8,
        ColorType::Gray(16) => Samples::Gray16,
        ColorType::RGB(8) | ColorType::Multiband { bit_depth: 8, num_samples: 3 } => Samples::Rgb8,
        ColorType::RGBA(8) | ColorType::Multiband { bit_depth: 8, num_samples: 4 } => Samples::Rgba8,
        other => return Err(format!("the image is {other:?}; an 8-bit RGB or RGBA image (or an 8/16-bit single band) was expected")),
    };
    if dec.find_tag_unsigned_vec::<u16>(Tag::SampleFormat).ok().flatten().is_some_and(|f| f.iter().any(|v| *v != 1)) {
        return Err("the samples are not unsigned integers".into());
    }
    if dec.find_tag_unsigned::<u16>(Tag::PlanarConfiguration).map_err(err)?.is_some_and(|p| p != 1) {
        return Err("the image stores its colour planes separately; a pixel-interleaved image was expected".into());
    }
    let scale = dec.get_tag_f64_vec(Tag::ModelPixelScaleTag).ok();
    let tie = dec.get_tag_f64_vec(Tag::ModelTiepointTag).ok();
    let (Some(scale), Some(tie)) = (scale, tie) else {
        if dec.find_tag(Tag::ModelTransformationTag).ok().flatten().is_some() {
            return Err("the GeoTIFF is georeferenced by a ModelTransformation matrix (rotated or sheared); a north-up pixel scale and tiepoint are needed".into());
        }
        return Err("the GeoTIFF has no pixel scale / tiepoint (it is not georeferenced)".into());
    };
    if scale.len() < 2 || tie.len() < 6 || !(scale[0] > 0.0 && scale[1] > 0.0 && scale[0].is_finite() && scale[1].is_finite()) {
        return Err("the GeoTIFF has no usable pixel scale / tiepoint".into());
    }
    let (dx, dy) = (scale[0], scale[1]);
    let mut left = tie[3] - tie[0] * dx;
    let mut top = tie[4] + tie[1] * dy;
    let keys = dec.get_tag_u32_vec(Tag::GeoKeyDirectoryTag).ok().unwrap_or_default();
    let key = |id: u32| keys.chunks(4).skip(1).find(|e| e.len() == 4 && e[0] == id && e[1] == 0).map(|e| e[3]);
    // GTRasterTypeGeoKey: 1 = PixelIsArea (the default), 2 = PixelIsPoint.
    if key(1025) == Some(2) {
        left -= dx / 2.0;
        top += dy / 2.0;
    }
    let (model, geographic, projected) = (key(1024), key(2048), key(3072));
    let usable = |c: Option<u32>| c.filter(|c| *c != 0 && *c != 32767);
    let epsg = if model == Some(1) || projected.is_some() { usable(projected) } else { usable(geographic) };
    let crs_keys = format!(
        "GTModelTypeGeoKey {}, ProjectedCSTypeGeoKey {}, GeographicTypeGeoKey {}",
        model.map_or("absent".into(), |v| v.to_string()),
        projected.map_or("absent".into(), |v| if v == 32767 { "32767 (user-defined)".into() } else { v.to_string() }),
        geographic.map_or("absent".into(), |v| if v == 32767 { "32767 (user-defined)".into() } else { v.to_string() }),
    );
    let nodata = dec.get_tag_ascii_string(Tag::GdalNodata).ok().and_then(|s| s.trim_matches(|c: char| c == '\0' || c.is_whitespace()).parse::<f64>().ok());
    Ok(GeoImage { width, height, left, top, dx, dy, epsg, crs_keys, samples, nodata })
}

/// The chunks (tiles or strips) of the first image that touch pixels `c0..c1` x `r0..r1`, as
/// `(index, file offset, byte count)`.
pub fn chunks_for<R: Read + Seek>(dec: &mut Decoder<R>, img: &GeoImage, c0: usize, c1: usize, r0: usize, r1: usize) -> Result<Vec<(u32, u64, u64)>, String> {
    let err = |e: tiff::TiffError| format!("cannot read the GeoTIFF chunk table: {e}");
    let (offsets, counts) = match dec.get_chunk_type() {
        ChunkType::Tile => (dec.get_tag_u64_vec(Tag::TileOffsets).map_err(err)?, dec.get_tag_u64_vec(Tag::TileByteCounts).map_err(err)?),
        ChunkType::Strip => (dec.get_tag_u64_vec(Tag::StripOffsets).map_err(err)?, dec.get_tag_u64_vec(Tag::StripByteCounts).map_err(err)?),
    };
    let (cw, ch) = dec.chunk_dimensions();
    let (cw, ch) = (cw as usize, ch as usize);
    let across = (img.width as usize).div_ceil(cw);
    let mut out = Vec::new();
    if c1 <= c0 || r1 <= r0 {
        return Ok(out);
    }
    for ty in r0 / ch..=(r1 - 1) / ch {
        for tx in c0 / cw..=(c1 - 1) / cw {
            let idx = ty * across + tx;
            let (Some(&off), Some(&n)) = (offsets.get(idx), counts.get(idx)) else {
                return Err(format!("the GeoTIFF chunk table has no entry {idx}"));
            };
            out.push((idx as u32, off, n));
        }
    }
    Ok(out)
}

/// A window of an image, averaged over `k` x `k` blocks of full-resolution pixels (`k = 1`: the pixels themselves).
/// Block `(i, j)` averages the valid pixels `c0 + i k .. c0 + (i + 1) k` x `r0 + j k .. r0 + (j + 1) k`.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub c0: usize,
    pub r0: usize,
    pub k: usize,
    pub w: usize,
    pub h: usize,
    /// Values per block: 1 or 3.
    pub channels: usize,
    /// `w * h * channels` values; NaN where the block holds no valid pixel.
    pub data: Vec<f32>,
}

impl Block {
    /// Fractional block position (centre convention) of a full-resolution position (centre convention).
    pub fn from_image(&self, c: f64, r: f64) -> (f64, f64) {
        let off = (self.k as f64 - 1.0) / 2.0;
        ((c - self.c0 as f64 - off) / self.k as f64, (r - self.r0 as f64 - off) / self.k as f64)
    }
    fn get(&self, i: i64, j: i64) -> Option<&[f32]> {
        if i < 0 || j < 0 || i >= self.w as i64 || j >= self.h as i64 {
            return None;
        }
        let o = (j as usize * self.w + i as usize) * self.channels;
        let v = &self.data[o..o + self.channels];
        (!v[0].is_nan()).then_some(v)
    }
}

/// Decode pixels `c0..c1` x `r0..r1` (whole blocks of `k`; a partial last block is dropped) and average every block
/// over its pixels for which `valid(samples)` holds. Chunks are read whole (the ones listed by [`chunks_for`]).
#[allow(clippy::too_many_arguments)]
pub fn read_block<R: Read + Seek>(
    dec: &mut Decoder<R>,
    img: &GeoImage,
    c0: usize,
    c1: usize,
    r0: usize,
    r1: usize,
    k: usize,
    valid: &dyn Fn(&[u16]) -> bool,
) -> Result<Block, String> {
    let err = |e: tiff::TiffError| format!("cannot decode the GeoTIFF: {e}");
    let k = k.max(1);
    let (w, h) = ((c1.saturating_sub(c0)) / k, (r1.saturating_sub(r0)) / k);
    if w == 0 || h == 0 {
        return Err(format!("the window {c0}..{c1} x {r0}..{r1} holds no whole {k} x {k} block"));
    }
    let (c1, r1) = (c0 + w * k, r0 + h * k);
    let spp = img.samples.per_pixel();
    let channels = img.samples.channels();
    let mut sum = vec![0f32; w * h * channels];
    let mut count = vec![0u32; w * h];
    let (cw, ch) = dec.chunk_dimensions();
    let (cw, ch) = (cw as usize, ch as usize);
    let across = (img.width as usize).div_ceil(cw);
    for (idx, _, _) in chunks_for(dec, img, c0, c1, r0, r1)? {
        let (tx, ty) = (idx as usize % across, idx as usize / across);
        let (dw, dh) = dec.chunk_data_dimensions(idx);
        let (dw, dh) = (dw as usize, dh as usize);
        let samples: Vec<u16> = match dec.read_chunk(idx).map_err(err)? {
            DecodingResult::U8(v) => v.into_iter().map(u16::from).collect(),
            DecodingResult::U16(v) => v,
            _ => return Err("expected 8- or 16-bit unsigned samples".into()),
        };
        let stride = if samples.len() == dw * dh * spp {
            dw
        } else if samples.len() == cw * ch * spp {
            cw
        } else {
            return Err(format!("unexpected chunk size {} for a {dw} x {dh} chunk of {spp} sample(s)", samples.len()));
        };
        for rr in 0..dh {
            let gr = ty * ch + rr;
            if gr < r0 || gr >= r1 {
                continue;
            }
            let br = (gr - r0) / k;
            for cc in 0..dw {
                let gc = tx * cw + cc;
                if gc < c0 || gc >= c1 {
                    continue;
                }
                let s = (rr * stride + cc) * spp;
                let p = &samples[s..s + spp];
                if !valid(p) {
                    continue;
                }
                let b = br * w + (gc - c0) / k;
                count[b] += 1;
                for (acc, v) in sum[b * channels..(b + 1) * channels].iter_mut().zip(p) {
                    *acc += f32::from(*v);
                }
            }
        }
    }
    let mut data = sum;
    for (b, n) in count.iter().enumerate() {
        for v in &mut data[b * channels..(b + 1) * channels] {
            *v = if *n == 0 { f32::NAN } else { *v / *n as f32 };
        }
    }
    Ok(Block { c0, r0, k, w, h, channels, data })
}

// ---------------------------------------------------------------------------------------------------------------
// Resampling onto the pack grid
// ---------------------------------------------------------------------------------------------------------------

/// Where the centre of every output pixel falls in a source image, in fractional full-resolution source pixels
/// (centre convention). Exact at grid nodes every few pixels, interpolated between them.
pub struct PixelMap {
    pub width_px: u32,
    pub height_px: u32,
    nodes_x: usize,
    nodes_y: usize,
    nodes: Vec<(f64, f64)>,
}

impl PixelMap {
    /// The output grid is `bounds` (pack millimetres, in `frame`) in `width_px` x `height_px` pixels, north row
    /// first; `to_image(lon, lat)` is the source position of a WGS84 point (e.g. [`GeoImage::position`]).
    pub fn new(bounds: RectMm, width_px: u32, height_px: u32, frame: &Frame, to_image: &dyn Fn(f64, f64) -> (f64, f64)) -> PixelMap {
        let (w, h) = (width_px as usize, height_px as usize);
        let nodes_x = w.div_ceil(NODE_STEP) + 1;
        let nodes_y = h.div_ceil(NODE_STEP) + 1;
        let (x0, y1) = (bounds.min.x_mm as f64 / 1000.0, bounds.max.y_mm as f64 / 1000.0);
        let (px, py) = (bounds.width_mm() as f64 / 1000.0 / w as f64, bounds.height_mm() as f64 / 1000.0 / h as f64);
        let mut nodes = Vec::with_capacity(nodes_x * nodes_y);
        for j in 0..nodes_y {
            for i in 0..nodes_x {
                // Node (i, j) is the centre of output pixel (i * STEP, j * STEP) (possibly past the last pixel).
                let x = x0 + ((i * NODE_STEP) as f64 + 0.5) * px;
                let y = y1 - ((j * NODE_STEP) as f64 + 0.5) * py;
                let (lon, lat) = frame.to_lonlat(x, y);
                nodes.push(to_image(lon, lat));
            }
        }
        PixelMap { width_px, height_px, nodes_x, nodes_y, nodes }
    }

    /// Source position of the centre of output pixel `(col, row)`.
    pub fn at(&self, col: u32, row: u32) -> (f64, f64) {
        let (i, j) = (col as usize / NODE_STEP, row as usize / NODE_STEP);
        let (fi, fj) = ((col as usize % NODE_STEP) as f64 / NODE_STEP as f64, (row as usize % NODE_STEP) as f64 / NODE_STEP as f64);
        let n = |a: usize, b: usize| self.nodes[b.min(self.nodes_y - 1) * self.nodes_x + a.min(self.nodes_x - 1)];
        let (a, b, c, d) = (n(i, j), n(i + 1, j), n(i, j + 1), n(i + 1, j + 1));
        let lerp = |p: f64, q: f64, t: f64| p + (q - p) * t;
        (lerp(lerp(a.0, b.0, fi), lerp(c.0, d.0, fi), fj), lerp(lerp(a.1, b.1, fi), lerp(c.1, d.1, fi), fj))
    }

    /// The source pixels needed (the nodes' extent plus `margin`), clamped to `0..width` x `0..height`:
    /// `(c0, c1, r0, r1)` and whether the clamp cut anything off.
    pub fn source_window(&self, width: u32, height: u32, margin: i64) -> ((usize, usize, usize, usize), bool) {
        let (mut cmin, mut cmax, mut rmin, mut rmax) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
        for (c, r) in &self.nodes {
            cmin = cmin.min(*c);
            cmax = cmax.max(*c);
            rmin = rmin.min(*r);
            rmax = rmax.max(*r);
        }
        let c0 = cmin.floor() as i64 - margin;
        let c1 = cmax.ceil() as i64 + 1 + margin;
        let r0 = rmin.floor() as i64 - margin;
        let r1 = rmax.ceil() as i64 + 1 + margin;
        let (w, h) = (i64::from(width), i64::from(height));
        let clipped = c0 < 0 || r0 < 0 || c1 > w || r1 > h;
        let cl = |v: i64, hi: i64| v.clamp(0, hi) as usize;
        ((cl(c0, w), cl(c1, w), cl(r0, h), cl(r1, h)), clipped)
    }
}

/// The interpolation kernel of [`resample`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kernel {
    /// The four nearest samples.
    Bilinear,
    /// Windowed sinc over 6 x 6 samples (a = 3); next to missing samples it falls back to bilinear.
    Lanczos3,
}

impl Kernel {
    pub fn name(self) -> &'static str {
        match self {
            Kernel::Bilinear => "bilinear",
            Kernel::Lanczos3 => "Lanczos-3",
        }
    }
}

/// An image on the output grid: `w * h * channels` values, NaN where nothing could be sampled.
#[derive(Clone, Debug, PartialEq)]
pub struct Resampled {
    pub w: usize,
    pub h: usize,
    pub channels: usize,
    pub data: Vec<f32>,
    /// Output pixels left without a value.
    pub missing: u64,
}

fn lanczos3(x: f64) -> f64 {
    let x = x.abs();
    if x < 1e-12 {
        1.0
    } else if x >= 3.0 {
        0.0
    } else {
        let px = std::f64::consts::PI * x;
        3.0 * px.sin() * (px / 3.0).sin() / (px * px)
    }
}

/// Sample `block` at every output pixel of `map` with `kernel`. Missing source samples get no weight.
pub fn resample(map: &PixelMap, block: &Block, kernel: Kernel) -> Resampled {
    let (w, h, nc) = (map.width_px as usize, map.height_px as usize, block.channels);
    let mut data = vec![f32::NAN; w * h * nc];
    let mut missing = 0u64;
    let mut acc = [0.0f64; 3];
    for row in 0..h {
        for col in 0..w {
            let (ic, ir) = map.at(col as u32, row as u32);
            let (bc, br) = block.from_image(ic, ir);
            let (i0, j0) = (bc.floor() as i64, br.floor() as i64);
            let (fc, fr) = (bc - i0 as f64, br - j0 as f64);
            let mut wsum = 0.0;
            acc.fill(0.0);
            let mut done = false;
            if kernel == Kernel::Lanczos3 {
                let wx: [f64; 6] = std::array::from_fn(|t| lanczos3(fc + 2.0 - t as f64));
                let wy: [f64; 6] = std::array::from_fn(|t| lanczos3(fr + 2.0 - t as f64));
                let mut complete = true;
                'taps: for (tj, wyj) in wy.iter().enumerate() {
                    for (ti, wxi) in wx.iter().enumerate() {
                        match block.get(i0 - 2 + ti as i64, j0 - 2 + tj as i64) {
                            Some(v) => {
                                let wt = wxi * wyj;
                                for (a, s) in acc.iter_mut().zip(v) {
                                    *a += wt * f64::from(*s);
                                }
                                wsum += wt;
                            }
                            None => {
                                complete = false;
                                break 'taps;
                            }
                        }
                    }
                }
                done = complete && wsum.abs() > 1e-9;
                if !done {
                    wsum = 0.0;
                    acc.fill(0.0);
                }
            }
            if !done {
                for (dc, dr, wt) in [(0, 0, (1.0 - fc) * (1.0 - fr)), (1, 0, fc * (1.0 - fr)), (0, 1, (1.0 - fc) * fr), (1, 1, fc * fr)] {
                    if wt <= 0.0 {
                        continue;
                    }
                    if let Some(v) = block.get(i0 + dc, j0 + dr) {
                        for (a, s) in acc.iter_mut().zip(v) {
                            *a += wt * f64::from(*s);
                        }
                        wsum += wt;
                    }
                }
            }
            let o = (row * w + col) * nc;
            if wsum > 1e-9 {
                for (d, a) in data[o..o + nc].iter_mut().zip(acc) {
                    *d = (a / wsum) as f32;
                }
            } else {
                missing += 1;
            }
        }
    }
    Resampled { w, h, channels: nc, data, missing }
}

/// 8-bit RGB of a 3-channel image of 0..255 values (rounded and clamped); a missing pixel is (0, 0, 0) (no data),
/// and a valid pixel that would round to (0, 0, 0) becomes (1, 0, 0) so that it does not read as no data.
pub fn to_rgb8_255(img: &Resampled) -> Vec<u8> {
    let mut out = vec![0u8; img.w * img.h * 3];
    for (px, o) in img.data.as_chunks::<3>().0.iter().zip(out.as_chunks_mut::<3>().0.iter_mut()) {
        if px[0].is_nan() {
            continue;
        }
        for (d, v) in o.iter_mut().zip(px) {
            *d = v.round().clamp(0.0, 255.0) as u8;
        }
        if *o == [0, 0, 0] {
            o[0] = 1;
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// The Sentinel-2 composite
// ---------------------------------------------------------------------------------------------------------------

/// Sentinel-2 L2A scene-classification (SCL) classes taken as a clear view of the ground: 4 vegetation, 5 not
/// vegetated (bare soil, built-up), 6 water, 7 unclassified. Every other class is left out of the median: 0 no data,
/// 1 saturated or defective, 2 dark area / cast shadow, 3 cloud shadow, 8 and 9 cloud (medium and high
/// probability), 10 thin cirrus, 11 snow or ice.
pub const SCL_CLEAR: [u8; 4] = [4, 5, 6, 7];

/// One scene on the common source grid: `rgb` holds `n * 3` surface reflectances (red, green, blue; NaN = no
/// data), `scl` the scene class of every pixel (0 = no data).
#[derive(Clone, Debug, PartialEq)]
pub struct SceneLayer {
    pub rgb: Vec<f32>,
    pub scl: Vec<u8>,
}

/// The per-pixel median of several scenes.
#[derive(Clone, Debug, PartialEq)]
pub struct Composite {
    /// `n * 3` reflectances, NaN where no scene has data.
    pub rgb: Vec<f32>,
    /// `clear_counts[k]`: pixels with exactly `k` clear observations.
    pub clear_counts: Vec<u64>,
    /// Pixels with no clear observation, made from the median of every valid observation instead.
    pub fallback_px: u64,
    /// Pixels with no valid observation at all.
    pub empty_px: u64,
}

fn median(v: &mut [f32]) -> f32 {
    v.sort_unstable_by(f32::total_cmp);
    let n = v.len();
    if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 }
}

/// For every pixel, the per-band median of the scenes whose SCL class there is in [`SCL_CLEAR`]; a pixel clear in
/// no scene takes the median of every scene with data there (classes 0 and 1 excluded), and is counted. With one
/// scene this is that scene.
pub fn composite(layers: &[SceneLayer], n_px: usize) -> Composite {
    let mut rgb = vec![f32::NAN; n_px * 3];
    let mut clear_counts = vec![0u64; layers.len() + 1];
    let (mut fallback_px, mut empty_px) = (0u64, 0u64);
    let mut picked: Vec<usize> = Vec::with_capacity(layers.len());
    let mut vals: Vec<f32> = Vec::with_capacity(layers.len());
    for p in 0..n_px {
        let has_data = |l: &SceneLayer| l.rgb[p * 3..p * 3 + 3].iter().all(|v| v.is_finite());
        picked.clear();
        picked.extend((0..layers.len()).filter(|&i| has_data(&layers[i]) && SCL_CLEAR.contains(&layers[i].scl[p])));
        clear_counts[picked.len()] += 1;
        if picked.is_empty() {
            picked.extend((0..layers.len()).filter(|&i| has_data(&layers[i]) && layers[i].scl[p] != 1));
            if picked.is_empty() {
                empty_px += 1;
                continue;
            }
            fallback_px += 1;
        }
        for band in 0..3 {
            vals.clear();
            vals.extend(picked.iter().map(|&i| layers[i].rgb[p * 3 + band]));
            rgb[p * 3 + band] = median(&mut vals);
        }
    }
    Composite { rgb, clear_counts, fallback_px, empty_px }
}

// ---------------------------------------------------------------------------------------------------------------
// True colour: stretch, gamma, saturation, unsharp mask
// ---------------------------------------------------------------------------------------------------------------

/// The low and high percentiles of the linear stretch, computed over the red, green and blue values of the field
/// together (one black and one white point for all three bands, so the colour balance of the reflectances holds).
pub const STRETCH_LOW_PCT: f64 = 1.0;
pub const STRETCH_HIGH_PCT: f64 = 99.0;
/// Display gamma: a stretched value `v` (0..1) is shown as `v^(1 / GAMMA)` (brighter mid-tones).
pub const GAMMA: f64 = 1.25;
/// Saturation gain about the Rec. 709 luma of each pixel (1 = unchanged).
pub const SATURATION: f64 = 1.15;
/// Unsharp mask on the luma: Gaussian blur of this standard deviation (output pixels) ...
pub const SHARPEN_SIGMA_PX: f64 = 1.0;
/// ... and this share of the difference added back.
pub const SHARPEN_AMOUNT: f64 = 0.5;
/// Histogram bin of the percentile search, reflectance.
const HIST_STEP: f64 = 1e-4;
const HIST_MIN: f64 = -0.2;
const HIST_BINS: usize = 22_000;

/// The [`STRETCH_LOW_PCT`] and [`STRETCH_HIGH_PCT`] percentiles of every value of every valid pixel of a 3-channel
/// image, to [`HIST_STEP`] (bin centres); `None` without a valid pixel.
pub fn stretch_limits(img: &Resampled) -> Option<(f64, f64)> {
    let mut hist = vec![0u64; HIST_BINS];
    let mut n = 0u64;
    for px in img.data.as_chunks::<3>().0 {
        if px.iter().any(|v| !v.is_finite()) {
            continue;
        }
        for v in px {
            let b = ((f64::from(*v) - HIST_MIN) / HIST_STEP).floor().clamp(0.0, (HIST_BINS - 1) as f64) as usize;
            hist[b] += 1;
            n += 1;
        }
    }
    if n == 0 {
        return None;
    }
    let at = |pct: f64| -> f64 {
        let target = ((pct / 100.0) * n as f64).ceil().max(1.0) as u64;
        let mut cum = 0u64;
        for (b, c) in hist.iter().enumerate() {
            cum += c;
            if cum >= target {
                return HIST_MIN + (b as f64 + 0.5) * HIST_STEP;
            }
        }
        HIST_MIN + (HIST_BINS as f64 - 0.5) * HIST_STEP
    };
    let (lo, hi) = (at(STRETCH_LOW_PCT), at(STRETCH_HIGH_PCT));
    Some((lo, if hi > lo { hi } else { lo + HIST_STEP }))
}

fn luma(p: &[f32]) -> f64 {
    0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2])
}

/// Reflectances to display values 0..1: `((v - lo) / (hi - lo))` clamped, then the [`GAMMA`] curve, then the
/// [`SATURATION`] gain about the luma (clamped). Missing pixels stay NaN.
pub fn true_colour(img: &Resampled, lo: f64, hi: f64) -> Resampled {
    let mut out = img.clone();
    for px in out.data.as_chunks_mut::<3>().0 {
        if px.iter().any(|v| !v.is_finite()) {
            px.fill(f32::NAN);
            continue;
        }
        for v in px.iter_mut() {
            *v = ((f64::from(*v) - lo) / (hi - lo)).clamp(0.0, 1.0).powf(1.0 / GAMMA) as f32;
        }
        let y = luma(px);
        for v in px.iter_mut() {
            *v = (y + SATURATION * (f64::from(*v) - y)).clamp(0.0, 1.0) as f32;
        }
    }
    out.missing = img.missing;
    out
}

fn gaussian(sigma: f64) -> Vec<f64> {
    let r = (3.0 * sigma).ceil().max(1.0) as i64;
    let k: Vec<f64> = (-r..=r).map(|x| (-(x * x) as f64 / (2.0 * sigma * sigma)).exp()).collect();
    let s: f64 = k.iter().sum();
    k.into_iter().map(|v| v / s).collect()
}

/// Separable blur of `v` (w x h) where `m` weighs each sample (0 = missing), normalised by the blurred weights.
fn masked_blur(v: &[f64], m: &[f64], w: usize, h: usize, k: &[f64]) -> Vec<f64> {
    let r = (k.len() / 2) as i64;
    let pass = |src: &[f64], horizontal: bool| -> Vec<f64> {
        let mut out = vec![0.0; w * h];
        for y in 0..h {
            for x in 0..w {
                let mut a = 0.0;
                for (t, kv) in k.iter().enumerate() {
                    let d = t as i64 - r;
                    let (xx, yy) = if horizontal { (x as i64 + d, y as i64) } else { (x as i64, y as i64 + d) };
                    if xx < 0 || yy < 0 || xx >= w as i64 || yy >= h as i64 {
                        continue;
                    }
                    a += kv * src[yy as usize * w + xx as usize];
                }
                out[y * w + x] = a;
            }
        }
        out
    };
    let vm: Vec<f64> = v.iter().zip(m).map(|(a, b)| a * b).collect();
    let num = pass(&pass(&vm, true), false);
    let den = pass(&pass(m, true), false);
    num.iter().zip(&den).map(|(n, d)| if *d > 1e-12 { n / d } else { 0.0 }).collect()
}

/// Unsharp mask on the luma of a 0..1 display image: each channel gains `amount * (Y - blur(Y))`, clamped. Missing
/// pixels are left out of the blur and stay missing.
pub fn unsharp(img: &mut Resampled, sigma: f64, amount: f64) {
    let (w, h) = (img.w, img.h);
    let mut y = vec![0.0; w * h];
    let mut m = vec![0.0; w * h];
    for (i, px) in img.data.as_chunks::<3>().0.iter().enumerate() {
        if px[0].is_finite() {
            y[i] = luma(px);
            m[i] = 1.0;
        }
    }
    let blur = masked_blur(&y, &m, w, h, &gaussian(sigma));
    for (i, px) in img.data.as_chunks_mut::<3>().0.iter_mut().enumerate() {
        if m[i] == 0.0 {
            continue;
        }
        let d = amount * (y[i] - blur[i]);
        for v in px.iter_mut() {
            *v = (f64::from(*v) + d).clamp(0.0, 1.0) as f32;
        }
    }
}

/// A 0..1 display image to 8-bit RGB (see [`to_rgb8_255`]).
pub fn to_rgb8(img: &Resampled) -> Vec<u8> {
    let mut scaled = img.clone();
    for v in &mut scaled.data {
        *v *= 255.0;
    }
    to_rgb8_255(&scaled)
}

/// The whole rendering of a reflectance image: stretch limits, [`true_colour`], [`unsharp`], 8-bit RGB. Returns the
/// pixels and the stretch limits (reflectance).
pub fn render_true_colour(img: &Resampled) -> Option<(Vec<u8>, (f64, f64))> {
    let (lo, hi) = stretch_limits(img)?;
    let mut tc = true_colour(img, lo, hi);
    unsharp(&mut tc, SHARPEN_SIGMA_PX, SHARPEN_AMOUNT);
    Some((to_rgb8(&tc), (lo, hi)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_mercator_and_geographic_round_trip() {
        let m = Crs::from_epsg(3857).unwrap();
        let (x, y) = m.forward(36.25, 50.0);
        // EPSG:3857 of (36.25, 50.0): 4035331.54, 6446275.84
        assert!((x - 4_035_331.54).abs() < 0.05 && (y - 6_446_275.84).abs() < 0.05, "{x} {y}");
        let (lon, lat) = m.inverse(x, y);
        assert!((lon - 36.25).abs() < 1e-9 && (lat - 50.0).abs() < 1e-9);
        assert_eq!(Crs::from_epsg(4326).unwrap().forward(36.0, 50.0), (36.0, 50.0));
        assert!(Crs::from_epsg(2056).is_none());
        let (ex, ny) = Crs::Wgs84.metres_per_unit(50.0);
        assert!((ex - 71_696.0).abs() < 5.0 && (ny - 111_229.0).abs() < 5.0, "{ex} {ny}");
    }

    #[test]
    fn lanczos_weights_interpolate_and_sum_to_one() {
        assert_eq!(lanczos3(0.0), 1.0);
        for k in 1..3 {
            assert!(lanczos3(f64::from(k)).abs() < 1e-12);
        }
        for f in [0.1, 0.25, 0.5, 0.9] {
            let s: f64 = (0..6).map(|t| lanczos3(f + 2.0 - f64::from(t))).sum();
            assert!((s - 1.0).abs() < 0.02, "{f}: {s}");
        }
    }

    #[test]
    fn the_median_ignores_one_outlier_and_averages_an_even_pair() {
        assert_eq!(median(&mut [0.1, 0.9, 0.12]), 0.12);
        assert!((median(&mut [0.1, 0.2]) - 0.15).abs() < 1e-6);
    }
}
