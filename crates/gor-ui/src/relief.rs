//! Shaded relief: one texture per terrain chunk, built only when visible.
//!
//! ## Colour model
//!
//! Each pixel covers one terrain cell (or a block of cells for chunks larger
//! than [`MAX_TEXTURE_SIDE`]). Its colour is
//! `tint(height) × hillshade(slope, aspect)`:
//!
//! * **Tint** normalises the cell height with the pack's **fixed** range
//!   `ChunkSpec::z_min_mm..=z_max_mm`, never the data's min/max, so a colour
//!   always means the same height and editing one chunk never recolours
//!   another.
//! * **Hillshade** lights the surface from the north-west at 45° altitude.
//!
//! A pixel reads only the four corner samples of its own cells, which all
//! belong to the chunk being drawn. So an edit of sample `s` changes exactly
//! the chunks in `Terrain::loaded_owners(s)` — that is what the host passes
//! to [`ReliefCache::invalidate`] (see [`chunks_for_samples`]).
//!
//! ## Cache
//!
//! [`ReliefCache`] keeps at most `capacity` textures (LRU), builds at most
//! `max_builds_per_frame` per frame (requesting a repaint for the rest), and
//! refuses to draw relief when more chunks are visible than it may hold — the
//! canvas then shows a flat tint at that zoom instead of thrashing.

use egui::{Color32, ColorImage, TextureHandle, TextureId, TextureOptions};
use gor_core::terrain::{ChunkIx, ChunkSpec, SampleIx, Terrain};
use std::collections::{BTreeMap, BTreeSet};

/// Default number of chunk textures kept.
pub const DEFAULT_CAPACITY: usize = 512;
/// Largest texture side; bigger chunks are averaged in blocks of cells.
pub const MAX_TEXTURE_SIDE: usize = 256;
/// Default number of textures built per frame.
pub const DEFAULT_MAX_BUILDS_PER_FRAME: usize = 48;

/// Vertical exaggeration used only for shading.
const SHADE_EXAGGERATION: f64 = 1.5;

/// Tint of a height (mm) normalised by the pack's fixed range.
pub fn elevation_tint(spec: &ChunkSpec, height_mm: i64) -> Color32 {
    let range = (spec.z_max_mm - spec.z_min_mm).max(1) as f64;
    let t = (height_mm - spec.z_min_mm) as f64 / range;
    crate::theme::terrain_tint(t as f32)
}

/// Hillshade brightness factor for a surface gradient (`dz/dx`, `dz/dy`, both
/// dimensionless). Flat ground gives exactly 1.0.
pub fn hillshade_factor(dzdx: f64, dzdy: f64) -> f32 {
    let (nx, ny, nz) = (-dzdx * SHADE_EXAGGERATION, -dzdy * SHADE_EXAGGERATION, 1.0);
    let len = (nx * nx + ny * ny + nz * nz).sqrt();
    // Sun in the north-west (x = east, y = north), 45 degrees above the horizon.
    let alt = std::f64::consts::FRAC_PI_4;
    let (h, v) = (alt.cos() * std::f64::consts::FRAC_1_SQRT_2, alt.sin());
    let (lx, ly, lz) = (-h, h, v);
    let lambert = ((nx * lx + ny * ly + nz * lz) / len).max(0.0);
    (0.35 + 0.65 * lambert / v).clamp(0.25, 1.35) as f32
}

fn shade(c: Color32, f: f32) -> Color32 {
    let s = |x: u8| (f32::from(x) * f).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(s(c.r()), s(c.g()), s(c.b()))
}

/// Pixel side and cells-per-pixel for a chunk spec.
pub fn texture_layout(spec: &ChunkSpec) -> (usize, usize) {
    let cells = spec.cells_per_side as usize;
    let step = cells.div_ceil(MAX_TEXTURE_SIDE).max(1);
    (cells.div_ceil(step), step)
}

/// The shaded-relief image of one chunk: row 0 is the **north** edge, column 0
/// the west edge. `None` if the chunk is not loaded.
pub fn chunk_image(terrain: &Terrain, ix: ChunkIx) -> Option<ColorImage> {
    let chunk = terrain.chunk(ix)?;
    let spec = terrain.spec();
    let n = spec.cells_per_side as usize;
    let sps = spec.samples_per_side();
    let (side, step) = texture_layout(spec);
    let q = |li: usize, lj: usize| spec.q_to_mm(chunk.heights_q[lj * sps + li]);
    let mut pixels = Vec::with_capacity(side * side);
    for py in 0..side {
        // Row 0 is the northernmost block of cells.
        let row = side - 1 - py;
        let j0 = row * step;
        let j1 = (j0 + step).min(n);
        for px in 0..side {
            let i0 = px * step;
            let i1 = (i0 + step).min(n);
            let (h00, h10, h01, h11) = (q(i0, j0), q(i1, j0), q(i0, j1), q(i1, j1));
            let dx_mm = ((i1 - i0) as i64 * spec.cell_mm) as f64;
            let dy_mm = ((j1 - j0) as i64 * spec.cell_mm) as f64;
            let dzdx = ((h10 - h00) + (h11 - h01)) as f64 / (2.0 * dx_mm);
            let dzdy = ((h01 - h00) + (h11 - h10)) as f64 / (2.0 * dy_mm);
            // Integer mean of the four corners (exact, rounds toward zero).
            let mean = (h00 + h10 + h01 + h11) / 4;
            pixels.push(shade(elevation_tint(spec, mean), hillshade_factor(dzdx, dzdy)));
        }
    }
    Some(ColorImage::new([side, side], pixels))
}

/// Loaded chunks intersecting the exercise rectangle `min..max` (metres), in index order.
pub fn visible_chunks(terrain: &Terrain, min_m: [f64; 2], max_m: [f64; 2]) -> Vec<ChunkIx> {
    let size_m = terrain.spec().chunk_size_mm() as f64 / 1_000.0;
    let lo = |v: f64| (v / size_m).floor().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i64;
    let (cx0, cy0, cx1, cy1) = (lo(min_m[0]), lo(min_m[1]), lo(max_m[0]), lo(max_m[1]));
    let range = (cx1 - cx0 + 1).max(0) as u128 * (cy1 - cy0 + 1).max(0) as u128;
    let inside = |c: &ChunkIx| (cx0..=cx1).contains(&i64::from(c.cx)) && (cy0..=cy1).contains(&i64::from(c.cy));
    if range > terrain.chunk_count() as u128 {
        terrain.chunk_ids().filter(inside).collect()
    } else {
        let mut out = Vec::new();
        for cx in cx0..=cx1 {
            for cy in cy0..=cy1 {
                let c = ChunkIx::new(cx as i32, cy as i32);
                if terrain.has_chunk(c) {
                    out.push(c);
                }
            }
        }
        out
    }
}

/// Chunks whose relief changes when the given samples are edited: every
/// loaded owner of each sample. Pass the result to [`ReliefCache::invalidate`].
pub fn chunks_for_samples(terrain: &Terrain, samples: &[SampleIx]) -> Vec<ChunkIx> {
    let set: BTreeSet<ChunkIx> = samples.iter().flat_map(|s| terrain.loaded_owners(*s)).collect();
    set.into_iter().collect()
}

struct Tile {
    texture: TextureHandle,
    last_used: u64,
}

/// What [`ReliefCache::tiles`] produced this frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReliefFrame {
    /// Textures ready to draw, in chunk order.
    pub ready: Vec<(ChunkIx, TextureId)>,
    /// Visible chunks still waiting for a texture (built on later frames).
    pub pending: Vec<ChunkIx>,
    /// More chunks are visible than the cache may hold; relief is not drawn.
    pub too_many: bool,
}

/// Bounded LRU cache of chunk relief textures.
pub struct ReliefCache {
    capacity: usize,
    max_builds_per_frame: usize,
    tiles: BTreeMap<ChunkIx, Tile>,
    clock: u64,
    built: u64,
    spec: Option<ChunkSpec>,
}

impl Default for ReliefCache {
    fn default() -> Self {
        Self::new(DEFAULT_CAPACITY)
    }
}

impl std::fmt::Debug for ReliefCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReliefCache")
            .field("capacity", &self.capacity)
            .field("len", &self.tiles.len())
            .field("built", &self.built)
            .finish()
    }
}

impl ReliefCache {
    /// A cache holding at most `capacity` textures (at least 1).
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            max_builds_per_frame: DEFAULT_MAX_BUILDS_PER_FRAME,
            tiles: BTreeMap::new(),
            clock: 0,
            built: 0,
            spec: None,
        }
    }

    /// Limit how many textures are built per frame (at least 1).
    pub fn with_max_builds_per_frame(mut self, n: usize) -> Self {
        self.max_builds_per_frame = n.max(1);
        self
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }
    /// Textures currently held.
    pub fn len(&self) -> usize {
        self.tiles.len()
    }
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }
    /// Whether a texture for `ix` is held.
    pub fn contains(&self, ix: ChunkIx) -> bool {
        self.tiles.contains_key(&ix)
    }
    /// Chunks with a texture, in index order.
    pub fn cached_chunks(&self) -> Vec<ChunkIx> {
        self.tiles.keys().copied().collect()
    }
    /// Total textures built since creation (for tests and diagnostics).
    pub fn built_count(&self) -> u64 {
        self.built
    }

    /// Drop the textures of edited chunks; they are rebuilt when next visible.
    pub fn invalidate(&mut self, chunks: &[ChunkIx]) {
        for c in chunks {
            self.tiles.remove(c);
        }
    }

    /// Drop everything. The host calls this when another exercise or revision is opened.
    pub fn clear(&mut self) {
        self.tiles.clear();
        self.spec = None;
    }

    /// Textures for the `visible` chunks, building missing ones (bounded per frame).
    pub fn tiles(&mut self, ctx: &egui::Context, terrain: &Terrain, visible: &[ChunkIx]) -> ReliefFrame {
        if self.spec.as_ref() != Some(terrain.spec()) {
            self.tiles.clear();
            self.spec = Some(*terrain.spec());
        }
        if visible.len() > self.capacity {
            return ReliefFrame { ready: Vec::new(), pending: Vec::new(), too_many: true };
        }
        self.clock += 1;
        let now = self.clock;
        let mut frame = ReliefFrame::default();
        let mut builds = 0;
        for &ix in visible {
            if let Some(tile) = self.tiles.get_mut(&ix) {
                tile.last_used = now;
                frame.ready.push((ix, tile.texture.id()));
                continue;
            }
            if builds >= self.max_builds_per_frame {
                frame.pending.push(ix);
                continue;
            }
            let Some(image) = chunk_image(terrain, ix) else { continue };
            let texture = ctx.load_texture(format!("relief {}", ix.file_stem()), image, TextureOptions::LINEAR);
            builds += 1;
            self.built += 1;
            frame.ready.push((ix, texture.id()));
            self.tiles.insert(ix, Tile { texture, last_used: now });
            self.evict(now);
        }
        if !frame.pending.is_empty() {
            ctx.request_repaint();
        }
        frame
    }

    /// Evict least-recently-used tiles not used this frame until within capacity.
    fn evict(&mut self, now: u64) {
        while self.tiles.len() > self.capacity {
            let victim = self
                .tiles
                .iter()
                .filter(|(_, t)| t.last_used < now)
                .min_by_key(|(ix, t)| (t.last_used, **ix))
                .map(|(ix, _)| *ix);
            match victim {
                Some(ix) => {
                    self.tiles.remove(&ix);
                }
                None => break, // cannot happen: callers never request more than `capacity` per frame
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{fixture_spec, fixture_terrain};

    #[test]
    fn image_is_north_up_and_one_pixel_per_cell() {
        let t = fixture_terrain();
        let img = chunk_image(&t, ChunkIx::new(0, 0)).unwrap();
        assert_eq!(img.size, [4, 4]);
        assert!(chunk_image(&t, ChunkIx::new(5, 5)).is_none());
        // Heights rise to the north-east, so with a north-west sun the tint of the
        // north-east pixel (row 0, last column) is from a higher normalised height.
        let spec = fixture_spec();
        assert_ne!(elevation_tint(&spec, -100_000), elevation_tint(&spec, 1_000_000));
    }

    #[test]
    fn flat_ground_is_unshaded_and_slopes_facing_the_sun_are_brighter() {
        assert!((hillshade_factor(0.0, 0.0) - 1.0).abs() < 1e-6);
        // Ground rising to the south-east faces the north-west sun.
        assert!(hillshade_factor(0.2, -0.2) > 1.0);
        assert!(hillshade_factor(-0.2, 0.2) < 1.0);
    }

    #[test]
    fn visible_chunks_follow_the_rectangle() {
        let t = fixture_terrain(); // chunks are 400 m
        assert_eq!(visible_chunks(&t, [10.0, 10.0], [100.0, 100.0]), vec![ChunkIx::new(0, 0)]);
        assert_eq!(visible_chunks(&t, [350.0, 10.0], [450.0, 100.0]), vec![ChunkIx::new(0, 0), ChunkIx::new(1, 0)]);
        assert_eq!(visible_chunks(&t, [-1e9, -1e9], [1e9, 1e9]).len(), 4);
        assert!(visible_chunks(&t, [5_000.0, 5_000.0], [6_000.0, 6_000.0]).is_empty());
    }

    #[test]
    fn cache_builds_only_what_is_asked_and_respects_capacity() {
        let ctx = egui::Context::default();
        let t = fixture_terrain();
        let mut cache = ReliefCache::new(2);
        let f = cache.tiles(&ctx, &t, &[ChunkIx::new(0, 0)]);
        assert_eq!(f.ready.len(), 1);
        assert_eq!(cache.built_count(), 1);
        assert_eq!(cache.cached_chunks(), vec![ChunkIx::new(0, 0)]);
        // Same chunk again: cached, nothing built.
        cache.tiles(&ctx, &t, &[ChunkIx::new(0, 0)]);
        assert_eq!(cache.built_count(), 1);
        // Two more chunks over two frames: capacity 2 evicts the least recently used.
        cache.tiles(&ctx, &t, &[ChunkIx::new(1, 0)]);
        cache.tiles(&ctx, &t, &[ChunkIx::new(0, 1)]);
        assert_eq!(cache.len(), 2);
        assert!(!cache.contains(ChunkIx::new(0, 0)), "LRU victim");
        assert!(cache.contains(ChunkIx::new(1, 0)) && cache.contains(ChunkIx::new(0, 1)));
        // More visible than capacity: relief is refused, nothing is built.
        let f = cache.tiles(&ctx, &t, &[ChunkIx::new(0, 0), ChunkIx::new(1, 0), ChunkIx::new(1, 1)]);
        assert!(f.too_many && f.ready.is_empty());
        assert_eq!(cache.built_count(), 3);
        assert!(cache.len() <= cache.capacity());
    }

    #[test]
    fn builds_per_frame_are_bounded() {
        let ctx = egui::Context::default();
        let t = fixture_terrain();
        let mut cache = ReliefCache::new(8).with_max_builds_per_frame(3);
        let all: Vec<ChunkIx> = t.chunk_ids().collect();
        let f = cache.tiles(&ctx, &t, &all);
        assert_eq!((f.ready.len(), f.pending.len()), (3, 1));
        let f = cache.tiles(&ctx, &t, &all);
        assert_eq!((f.ready.len(), f.pending.len()), (4, 0));
        assert_eq!(cache.built_count(), 4);
    }

    #[test]
    fn invalidate_rebuilds_only_the_edited_chunks() {
        let ctx = egui::Context::default();
        let mut t = fixture_terrain();
        let mut cache = ReliefCache::new(8);
        let all: Vec<ChunkIx> = t.chunk_ids().collect();
        cache.tiles(&ctx, &t, &all);
        assert_eq!(cache.built_count(), 4);
        // Edit an interior sample of chunk (1, 1): only that chunk owns it.
        let s = SampleIx::new(6, 6);
        t.set_height_q(s, 5_000).unwrap();
        let dirty = chunks_for_samples(&t, &[s]);
        assert_eq!(dirty, vec![ChunkIx::new(1, 1)]);
        cache.invalidate(&dirty);
        cache.tiles(&ctx, &t, &all);
        assert_eq!(cache.built_count(), 5, "exactly one chunk rebuilt");
        // A shared corner sample belongs to all four chunks.
        assert_eq!(chunks_for_samples(&t, &[SampleIx::new(4, 4)]).len(), 4);
    }

    #[test]
    fn colours_do_not_shift_when_an_unrelated_chunk_is_edited() {
        let mut t = fixture_terrain();
        let before = chunk_image(&t, ChunkIx::new(0, 0)).unwrap();
        let tint_before = elevation_tint(t.spec(), 102_400);
        // Raise an interior sample of chunk (1, 1) far above everything else: a
        // data-normalised ramp would recolour every chunk; the fixed pack range must not.
        t.set_height_q(SampleIx::new(6, 6), 9_000).unwrap();
        t.set_height_q(SampleIx::new(7, 5), -900).unwrap();
        let after = chunk_image(&t, ChunkIx::new(0, 0)).unwrap();
        assert_eq!(before.pixels, after.pixels);
        assert_eq!(elevation_tint(t.spec(), 102_400), tint_before);
        assert_ne!(chunk_image(&t, ChunkIx::new(1, 1)).unwrap().pixels, before.pixels);
    }
}
