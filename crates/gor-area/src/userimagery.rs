//! User-supplied imagery for a real-terrain pack (`gor-area imagery --pack <dir> --file <GeoTIFF>`): a drone
//! orthophoto or licensed aerial/satellite image the user holds, as any north-up 8-bit RGB or RGBA GeoTIFF in a WGS84
//! UTM zone, WGS84 longitude/latitude or Web Mercator.
//!
//! The image is reprojected by inverse mapping (pack frame -> lon/lat -> the file's CRS) onto the pack's grid at
//! `--gsd-m` (default: the file's own pixel size, never finer than [`MIN_GSD_MM`] and coarsened until the grid
//! fits [`MAX_IMAGERY_PIXELS`]); a file much finer than the output is first averaged over whole blocks of pixels, then
//! sampled bilinearly. Colours are kept as supplied. The output covers the part of the terrain the file overlaps
//! (snapped to the output grid). The credit the user passes with `--attribution` goes into `imagery.json`'s source,
//! `ATTRIBUTION.md`, the manifest's attribution and the summary; the pack says the image is user-supplied.

use crate::error::{AreaError, today_iso};
use crate::imagery::{AddOutcome, Install, Utm, encode_png, install, is_date, metres, open_pack};
use crate::net::Net;
use crate::proj::Frame;
use crate::raster::{self, Crs, Kernel, PixelMap, SUPPORTED_EPSG, Samples, geo_image, read_block};
use gor_core::canon::to_canonical_bytes;
use gor_core::geom::{PointMm, RectMm};
use gor_core::imagery::{Imagery, ImageryMeta, MAX_IMAGERY_PIXELS};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tiff::decoder::Decoder;
use tiff::tags::Tag;

/// First line of the imagery section of `ATTRIBUTION.md` for a user-supplied image.
pub const ATTRIBUTION_HEADING: &str = "## 4. Imagery: user-supplied";
/// Start of the manifest description sentence of a user-supplied image.
pub const DESCRIPTION_MARK: &str = " User-supplied imagery";
/// Start of the `geo_source.attribution` line of a user-supplied image.
pub const NOTICE_PREFIX: &str = "Imagery: ";
/// Start of `imagery.json`'s `meta.source` of a user-supplied image (how a reader tells it from Copernicus data).
pub const SOURCE_PREFIX: &str = gor_core::imagery::USER_SUPPLIED_PREFIX;
/// Finest output pixel, millimetres.
pub const MIN_GSD_MM: u32 = 250;
/// Largest block of file pixels averaged into one sample before the bilinear step.
const MAX_DECIMATION: usize = 64;
/// A PNG over this size gets a note suggesting a coarser `--gsd-m` (the image is still written).
const PNG_NOTE_BYTES: usize = 16_000_000;
const STEP: &str = "imagery-file";

/// `gor-area imagery --file`: which pack, which file, whose credit.
#[derive(Clone, Debug)]
pub struct FileOptions {
    pub pack: PathBuf,
    pub file: PathBuf,
    /// The credit line the imagery's licence asks for (required).
    pub attribution: String,
    /// Output pixel size, metres (default: the file's own).
    pub gsd_m: Option<f64>,
    /// Capture date `YYYY-MM-DD` (default: the file's TIFF `DateTime` tag).
    pub acquired: Option<String>,
    pub summary: Option<PathBuf>,
    pub retrieved: Option<String>,
}

/// A user-supplied image on the pack grid and how it was made.
#[derive(Clone, Debug)]
pub struct FileImage {
    pub imagery: Imagery,
    pub png: Vec<u8>,
    pub json: Vec<u8>,
    pub file_name: String,
    pub file_bytes: u64,
    pub crs: Crs,
    pub samples: Samples,
    /// The file's pixel size on the ground at the field, metres.
    pub source_gsd_m: f64,
    /// File pixels averaged per block side before sampling (1 = none).
    pub decimation: usize,
    /// Output pixels with no valid file pixel (black).
    pub nodata_px: u64,
    /// The output pixel size asked for (or the file's), millimetres, before the floor and the pixel limit.
    pub gsd_asked_mm: u32,
    /// What stated the capture date.
    pub acquired_from: &'static str,
    /// Notes for the user (floor, coarsening, size).
    pub notes: Vec<String>,
}

fn crs_remedy(path: &Path, frame: &Frame) -> String {
    let utm = Utm::for_lonlat(frame.lon0(), frame.lat0());
    format!(
        "reproject it, e.g. gdalwarp -t_srs EPSG:{} -r cubic -co COMPRESS=DEFLATE \"{}\" out.tif, then pass --file out.tif (supported: {SUPPORTED_EPSG})",
        utm.epsg,
        path.display()
    )
}

/// Read, reproject and encode a user-supplied GeoTIFF over the terrain rectangle `terrain` of `frame`.
pub fn file_image(path: &Path, attribution: &str, gsd_m: Option<f64>, acquired: Option<&str>, frame: &Frame, terrain: RectMm) -> Result<FileImage, AreaError> {
    let attribution = attribution.trim();
    if attribution.is_empty() {
        return Err(AreaError::usage("--attribution is empty", "give the credit line the imagery's licence asks for, e.g. --attribution \"(c) 2026 Example Survey Ltd\""));
    }
    if let Some(d) = acquired
        && !is_date(d)
    {
        return Err(AreaError::usage(format!("--acquired must be a YYYY-MM-DD date, got '{d}'"), "example: --acquired 2026-06-14"));
    }
    if let Some(g) = gsd_m
        && !(g.is_finite() && g > 0.0 && g <= 1000.0)
    {
        return Err(AreaError::usage(format!("--gsd-m {g} is not a pixel size"), "give metres per pixel, e.g. --gsd-m 0.5"));
    }
    let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
    let file = std::fs::File::open(path).map_err(|e| AreaError::io(STEP, "cannot open the imagery file", path, &e))?;
    let file_bytes = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut dec = Decoder::new(std::io::BufReader::new(file))
        .map_err(|e| AreaError::new(STEP, format!("{name} is not a readable TIFF: {e}"), "pass a GeoTIFF (.tif), e.g. one written by gdal_translate -of GTiff"))?;
    let format_remedy = "save it as a north-up 8-bit RGB or RGBA GeoTIFF with DEFLATE, LZW or no compression, e.g. gdal_translate -ot Byte -b 1 -b 2 -b 3 -co COMPRESS=DEFLATE in.tif out.tif (gdalwarp it first if it is rotated)";
    let img = geo_image(&mut dec).map_err(|m| AreaError::new(STEP, format!("{name}: {m}"), format_remedy))?;
    if !matches!(img.samples, Samples::Rgb8 | Samples::Rgba8) {
        return Err(AreaError::new(STEP, format!("{name} is {}; an 8-bit RGB or RGBA image is needed", img.samples.describe()), format_remedy));
    }
    let crs = match img.epsg {
        Some(e) => Crs::from_epsg(e).ok_or_else(|| AreaError::new(STEP, format!("{name} is in EPSG:{e}, which gor-area does not reproject"), crs_remedy(path, frame)))?,
        None => return Err(AreaError::new(STEP, format!("{name} does not name a supported coordinate system ({})", img.crs_keys), crs_remedy(path, frame))),
    };
    let tag_date = dec.get_tag_ascii_string(Tag::DateTime).ok().and_then(|s| {
        let d = s.get(..10)?.replace(':', "-");
        is_date(&d).then_some(d)
    });
    let (acquired, acquired_from) = match (acquired, tag_date) {
        (Some(d), _) => (d.to_string(), "--acquired"),
        (None, Some(d)) => (d, "the file's TIFF DateTime tag"),
        (None, None) => {
            return Err(AreaError::usage(format!("{name} does not state when it was captured (no TIFF DateTime tag)"), "pass --acquired YYYY-MM-DD, the capture date of the imagery"));
        }
    };

    // ---- where the file lies in the pack frame ----
    let (iw, ih) = (f64::from(img.width), f64::from(img.height));
    let (mut xmin, mut xmax, mut ymin, mut ymax) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
    let (mut wlon, mut elon, mut slat, mut nlat) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
    for k in 0..=32 {
        let t = f64::from(k) / 32.0;
        for (c, r) in [(t * iw, 0.0), (t * iw, ih), (0.0, t * ih), (iw, t * ih)] {
            let (lon, lat) = crs.inverse(img.left + c * img.dx, img.top - r * img.dy);
            if !(lon.is_finite() && lat.is_finite() && lon.abs() <= 180.0 && lat.abs() <= 85.0) {
                continue;
            }
            wlon = wlon.min(lon);
            elon = elon.max(lon);
            slat = slat.min(lat);
            nlat = nlat.max(lat);
            let (x, y) = frame.to_local(lon, lat);
            xmin = xmin.min(x);
            xmax = xmax.max(x);
            ymin = ymin.min(y);
            ymax = ymax.max(y);
        }
    }
    let t = |v: i64| v as f64 / 1000.0;
    let (ix0, ix1) = (xmin.max(t(terrain.min.x_mm)), xmax.min(t(terrain.max.x_mm)));
    let (iy0, iy1) = (ymin.max(t(terrain.min.y_mm)), ymax.min(t(terrain.max.y_mm)));
    let (fw, fs) = frame.to_lonlat(t(terrain.min.x_mm), t(terrain.min.y_mm));
    let (fe, fn_) = frame.to_lonlat(t(terrain.max.x_mm), t(terrain.max.y_mm));
    let no_overlap = |what: String| {
        AreaError::new(
            STEP,
            what,
            format!("pass a GeoTIFF that covers (part of) the field: longitude {fw:.5} to {fe:.5}, latitude {fs:.5} to {fn_:.5} (WGS84)"),
        )
    };
    if !(ix0 < ix1 && iy0 < iy1) {
        let extent = if wlon.is_finite() {
            format!("longitude {wlon:.5} to {elon:.5}, latitude {slat:.5} to {nlat:.5}")
        } else {
            "no valid longitude/latitude (the coordinates do not fit the stated CRS)".to_string()
        };
        return Err(no_overlap(format!("{name} does not overlap the field: it covers {extent} ({})", crs.name())));
    }

    // ---- the output grid ----
    let (_, clat) = frame.to_lonlat((ix0 + ix1) / 2.0, (iy0 + iy1) / 2.0);
    let (mx, my) = crs.metres_per_unit(clat);
    let (src_x, src_y) = (img.dx * mx, img.dy * my);
    let source_gsd_m = (src_x * src_y).sqrt();
    let gsd_asked_mm = ((gsd_m.unwrap_or(source_gsd_m) * 1000.0).round().max(1.0)) as u32;
    let mut notes = Vec::new();
    let mut gsd = gsd_asked_mm;
    if gsd < MIN_GSD_MM {
        notes.push(format!("{} m is finer than the {} m floor; the image is made at {} m", metres(gsd), metres(MIN_GSD_MM), metres(MIN_GSD_MM)));
        gsd = MIN_GSD_MM;
    }
    let snap = |g: u32| -> Option<RectMm> {
        let g = i64::from(g);
        let along = |a: f64, b: f64, lo: i64, hi: i64| -> Option<(i64, i64)> {
            let k0 = ((a * 1000.0 - lo as f64) / g as f64).floor().max(0.0) as i64;
            let kmax = (hi - lo) / g;
            let k1 = (((b * 1000.0 - lo as f64) / g as f64).ceil() as i64).min(kmax);
            (k1 > k0).then_some((lo + k0 * g, lo + k1 * g))
        };
        let (x0, x1) = along(ix0, ix1, terrain.min.x_mm, terrain.max.x_mm)?;
        let (y0, y1) = along(iy0, iy1, terrain.min.y_mm, terrain.max.y_mm)?;
        Some(RectMm { min: PointMm::new(x0, y0), max: PointMm::new(x1, y1) })
    };
    let size = |b: RectMm, g: u32| ((b.width_mm() / i64::from(g)) as u64, (b.height_mm() / i64::from(g)) as u64);
    let mut bounds = snap(gsd).ok_or_else(|| no_overlap(format!("{name} overlaps the field by less than one {} m pixel", metres(gsd))))?;
    let (mut w, mut h) = size(bounds, gsd);
    if w * h > MAX_IMAGERY_PIXELS {
        let before = gsd;
        while w * h > MAX_IMAGERY_PIXELS {
            let f = ((w * h) as f64 / MAX_IMAGERY_PIXELS as f64).sqrt();
            gsd = ((f64::from(gsd) * f).ceil() as u32).max(gsd + 1);
            bounds = snap(gsd).ok_or_else(|| no_overlap(format!("{name} overlaps the field by less than one {} m pixel", metres(gsd))))?;
            (w, h) = size(bounds, gsd);
        }
        notes.push(format!(
            "at {} m the image would pass the {} x {} pixel limit; it is made at {} m instead ({w} x {h} px)",
            metres(before),
            (MAX_IMAGERY_PIXELS as f64).sqrt(),
            (MAX_IMAGERY_PIXELS as f64).sqrt(),
            metres(gsd)
        ));
    }
    let (width_px, height_px) = (w as u32, h as u32);

    // ---- read (block-averaged when the file is much finer) and resample ----
    let decimation = ((f64::from(gsd) / 1000.0 / src_x.max(src_y)).floor() as usize).clamp(1, MAX_DECIMATION);
    let map = PixelMap::new(bounds, width_px, height_px, frame, &|lon, lat| img.position(&crs, lon, lat));
    let ((c0, c1, r0, r1), _) = map.source_window(img.width, img.height, 2 * decimation as i64 + 2);
    if c1 <= c0 || r1 <= r0 {
        return Err(no_overlap(format!("{name} does not overlap the field")));
    }
    let nodata = img.nodata.filter(|v| (0.0..=255.0).contains(v) && v.fract() == 0.0).map(|v| v as u16);
    let alpha = img.samples == Samples::Rgba8;
    let valid = move |p: &[u16]| if alpha { p[3] != 0 } else { nodata.is_none_or(|v| !(p[0] == v && p[1] == v && p[2] == v)) };
    let block = read_block(&mut dec, &img, c0, c1, r0, r1, decimation, &valid).map_err(|m| AreaError::new(STEP, format!("{name}: {m}"), format_remedy))?;
    let res = raster::resample(&map, &block, Kernel::Bilinear);
    let total = u64::from(width_px) * u64::from(height_px);
    if res.missing >= total {
        return Err(no_overlap(format!("none of {name}'s valid pixels fall in the field")));
    }
    let rgb = raster::to_rgb8_255(&res);
    let gsd_mm = u32::try_from(bounds.width_mm() / i64::from(width_px)).unwrap_or(gsd);
    let meta = ImageryMeta {
        source: format!(
            "{SOURCE_PREFIX}, not Copernicus data: {attribution}. File {name} ({}, {}, {:.3} m pixels), reprojected to the pack frame at {} m ({}bilinear), colours as supplied",
            img.samples.describe(),
            crs.name(),
            source_gsd_m,
            metres(gsd_mm),
            if decimation > 1 { format!("{decimation} x {decimation} block average, then ") } else { String::new() }
        ),
        scene_id: name.clone(),
        acquired,
        cloud_cover_pct: 0,
        gsd_mm,
    };
    let imagery = Imagery { bounds, width_px, height_px, rgb, meta };
    imagery.validate(terrain).map_err(|e| AreaError::new(STEP, format!("the image is invalid: {e}"), "report this bug with the file's gdalinfo"))?;
    let png = encode_png(width_px, height_px, &imagery.rgb).map_err(|e| AreaError::new(STEP, format!("cannot encode the PNG: {e}"), "report this bug"))?;
    if png.len() > PNG_NOTE_BYTES {
        notes.push(format!("imagery.png is {:.1} MB; pass a coarser --gsd-m for a smaller pack", png.len() as f64 / 1e6));
    }
    let json = to_canonical_bytes(&imagery.info()).map_err(|e| AreaError::new(STEP, format!("cannot write imagery.json: {e}"), "report this bug"))?;
    Ok(FileImage {
        imagery,
        png,
        json,
        file_name: name,
        file_bytes,
        crs,
        samples: img.samples,
        source_gsd_m,
        decimation,
        nodata_px: res.missing,
        gsd_asked_mm,
        acquired_from,
        notes,
    })
}

/// The `ATTRIBUTION.md` section for a user-supplied image.
pub fn attribution_section(img: &FileImage, attribution: &str, retrieved: &str) -> String {
    let b = img.imagery.bounds;
    let m = |v: i64| metres(u32::try_from(v.unsigned_abs()).unwrap_or(u32::MAX)).to_string();
    let signed = |v: i64| if v < 0 { format!("-{}", m(v)) } else { m(v) };
    format!(
        "{ATTRIBUTION_HEADING}

{attribution}

- File: `{name}` ({bytes} bytes): {samples}, {crs}, {src:.3} m pixels on the ground; captured {acquired} (as stated by
  {from}).
- Supplied by the user of gor-area on {retrieved}. It is not Copernicus or OpenStreetMap data: its licence and the
  credit above are the supplier's, passed with `--attribution`; this pack grants no right to it beyond that licence.

How the image was made (`imagery.png`, `imagery.json`; display only, not part of the simulation): every pixel of the
output grid ({gsd} m, {w} x {h} pixels, {x0}..{x1} m east and {y0}..{y1} m north in the pack frame, north row first)
was mapped from the local frame to longitude/latitude and on to the file's coordinate system, and its colour was
interpolated bilinearly{block}. Colours are as supplied, not edited. {nodata} output pixel(s) had no valid file pixel
and are black.
",
        name = img.file_name,
        bytes = img.file_bytes,
        samples = img.samples.describe(),
        crs = img.crs.name(),
        src = img.source_gsd_m,
        acquired = img.imagery.meta.acquired,
        from = img.acquired_from,
        gsd = metres(img.imagery.meta.gsd_mm),
        w = img.imagery.width_px,
        h = img.imagery.height_px,
        x0 = signed(b.min.x_mm),
        x1 = signed(b.max.x_mm),
        y0 = signed(b.min.y_mm),
        y1 = signed(b.max.y_mm),
        block = if img.decimation > 1 { format!(" from {0} x {0} block averages of the file's pixels", img.decimation) } else { String::new() },
        nodata = img.nodata_px,
    )
}

/// The summary's `imagery` block for a user-supplied image.
pub fn summary_block(img: &FileImage, attribution: &str, retrieved: &str) -> Value {
    let b = img.imagery.bounds;
    json!({
        "kind": "user-supplied",
        "source": img.imagery.meta.source,
        "scene_id": img.imagery.meta.scene_id,
        "file": img.file_name,
        "file_bytes": img.file_bytes,
        "attribution": attribution,
        "acquired": img.imagery.meta.acquired,
        "acquired_from": img.acquired_from,
        "epsg": img.crs.epsg(),
        "crs": img.crs.name(),
        "samples": img.samples.describe(),
        "source_gsd_m": (img.source_gsd_m * 1e4).round() / 1e4,
        "gsd_asked_m": f64::from(img.gsd_asked_mm) / 1000.0,
        "gsd_m": f64::from(img.imagery.meta.gsd_mm) / 1000.0,
        "decimation": img.decimation,
        "bounds_mm": [b.min.x_mm, b.min.y_mm, b.max.x_mm, b.max.y_mm],
        "width_px": img.imagery.width_px,
        "height_px": img.imagery.height_px,
        "nodata_px": img.nodata_px,
        "png_bytes": img.png.len(),
        "json_bytes": img.json.len(),
        "resampling": "inverse mapping per output pixel (local transverse Mercator -> lon/lat -> the file's CRS), block average when the file is finer, then bilinear",
        "retrieved": retrieved,
        "notes": img.notes,
    })
}

/// Add (or replace) the image of an existing real-terrain pack with a user-supplied GeoTIFF (no network).
pub fn add_file_to_pack(opts: &FileOptions, net: &Net) -> Result<AddOutcome, AreaError> {
    let p = open_pack(&opts.pack)?;
    net.reporter.event(&crate::error::Event { step: STEP, detail: format!("reading {}", opts.file.display()), done: 0, total: 1 });
    let img = file_image(&opts.file, &opts.attribution, opts.gsd_m, opts.acquired.as_deref(), &p.frame, p.bounds)?;
    for n in &img.notes {
        net.reporter.note(&format!("  imagery: {n}"));
    }
    net.reporter.event(&crate::error::Event {
        step: STEP,
        detail: format!("{} x {} px at {} m from {}", img.imagery.width_px, img.imagery.height_px, metres(img.imagery.meta.gsd_mm), img.crs.name()),
        done: 1,
        total: 1,
    });
    let attribution = opts.attribution.trim().to_string();
    let retrieved = opts.retrieved.clone().unwrap_or_else(today_iso);
    let block = summary_block(&img, &attribution, &retrieved);
    let inst = Install {
        png: img.png.clone(),
        json: img.json.clone(),
        section: attribution_section(&img, &attribution, &retrieved),
        sentence: format!(
            "{DESCRIPTION_MARK} ({} m, captured {}; {attribution}) is included for display.",
            metres(img.imagery.meta.gsd_mm),
            img.imagery.meta.acquired
        ),
        notice: format!("{NOTICE_PREFIX}{attribution}"),
        label: img.file_name.clone(),
    };
    let (hash, summary_path) = install(net, &opts.pack, &p, &inst, opts.summary.as_deref(), &block)?;
    Ok(AddOutcome {
        pack_dir: opts.pack.clone(),
        content_hash: hash,
        meta: img.imagery.meta.clone(),
        width_px: img.imagery.width_px,
        height_px: img.imagery.height_px,
        png_bytes: img.png.len(),
        summary_path,
        summary_block: block,
        stats: net.stats(),
    })
}
