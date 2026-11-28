//! The terrain grid: one global lattice of integer height samples, stored in
//! square chunks that **share their edge samples**.
//!
//! * Sample `(i, j)` sits at `x = i * cell_mm`, `y = j * cell_mm`.
//! * A chunk `(cx, cy)` with `C = cells_per_side` covers samples
//!   `i in cx*C ..= cx*C + C`, `j in cy*C ..= cy*C + C` — so it holds
//!   `(C+1) x (C+1)` samples and its east/north edge samples are the west/south
//!   edge samples of its neighbours.
//! * Heights are stored as `i16` quanta: `height_mm = q * z_quantum_mm`.
//!   One quantum is the "stored height increment" the acceptance tests refer to.
//! * The same samples feed the 2D editor and the physics/3D scene. Nothing
//!   resamples them in between.
//!
//! Edits go through [`Terrain::set_height_q`], which writes every loaded chunk
//! that owns the sample, so seams cannot diverge.

use crate::canon::{LineDigest, sha256_hex, to_canonical_bytes};
use crate::geom::{PointMm, RectMm, div_floor, rem_floor};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Sentinel returned in extracted patches where no chunk is loaded.
/// Never a legal stored height (see [`ChunkSpec::mm_to_q`]).
pub const MISSING_Q: i16 = i16::MIN;

/// Largest horizontal sample spacing a spec may declare (1 km).
pub const MAX_CELL_MM: i64 = 1_000_000;
/// Largest stored height increment a spec may declare (1 km).
pub const MAX_Z_QUANTUM_MM: i64 = 1_000_000;
/// Heights in a spec stay within +-this many millimetres.
pub const MAX_Z_MM: i64 = 1_000_000_000_000;
/// Most samples [`Terrain::extract_patch`] will copy out in one block.
pub const MAX_PATCH_SAMPLES: usize = 4_194_304;

/// A lattice sample index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
pub struct SampleIx {
    pub i: i64,
    pub j: i64,
}

impl SampleIx {
    pub const fn new(i: i64, j: i64) -> Self {
        Self { i, j }
    }
}

/// A chunk index. Ordered by `cx`, then `cy`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
pub struct ChunkIx {
    pub cx: i32,
    pub cy: i32,
}

impl ChunkIx {
    pub const fn new(cx: i32, cy: i32) -> Self {
        Self { cx, cy }
    }
    /// File stem used inside packs, e.g. `c+0012_-0003`. Stems are stable and
    /// unique per chunk, but their lexical order is **not** index order (`+`
    /// sorts before `-`, and negative numbers carry a sign): sort by
    /// [`ChunkIx`] (`Ord`) when index order matters.
    pub fn file_stem(&self) -> String {
        format!("c{:+05}_{:+05}", self.cx, self.cy)
    }
}

/// Terrain errors. Each names what was wrong, not just that something was.
#[derive(Debug, thiserror::Error, PartialEq, Eq, Clone)]
pub enum TerrainError {
    #[error("chunk spec is invalid: {0}")]
    InvalidSpec(String),
    #[error("chunk {chunk:?} has {found} samples, expected {expected}")]
    WrongChunkLength { chunk: ChunkIx, expected: usize, found: usize },
    #[error("height {height_mm} mm is outside the pack range {z_min_mm}..={z_max_mm} mm")]
    HeightOutOfRange { height_mm: i64, z_min_mm: i64, z_max_mm: i64 },
    #[error("height {height_mm} mm is not a multiple of the stored increment {z_quantum_mm} mm")]
    NotOnQuantum { height_mm: i64, z_quantum_mm: i64 },
    #[error("no loaded chunk contains sample ({i}, {j})")]
    SampleNotLoaded { i: i64, j: i64 },
    #[error("seam mismatch at sample ({i}, {j}): chunk {a:?} has {a_q}, chunk {b:?} has {b_q}")]
    SeamMismatch { i: i64, j: i64, a: ChunkIx, a_q: i16, b: ChunkIx, b_q: i16 },
    #[error("chunk {chunk:?} contains the reserved missing-height sentinel")]
    ReservedValue { chunk: ChunkIx },
    #[error("patch of {cols} x {rows} samples is larger than the limit of {max} samples")]
    PatchTooLarge { cols: u32, rows: u32, max: usize },
}

/// Pack-wide description of the lattice. Fixed for the life of a pack so that
/// edits never change how existing samples are interpreted or normalised.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkSpec {
    /// Cells along one side of a chunk (`C`). A chunk holds `(C+1)^2` samples.
    pub cells_per_side: u32,
    /// Horizontal sample spacing.
    pub cell_mm: i64,
    /// The stored height increment.
    pub z_quantum_mm: i64,
    /// Lowest height any sample may take (fixed normalisation floor).
    pub z_min_mm: i64,
    /// Highest height any sample may take (fixed normalisation ceiling).
    pub z_max_mm: i64,
}

impl ChunkSpec {
    /// Check the spec is usable.
    pub fn validate(&self) -> Result<(), TerrainError> {
        let bad = |m: &str| Err(TerrainError::InvalidSpec(m.to_string()));
        if self.cells_per_side == 0 || self.cells_per_side > 1024 {
            return bad("cells_per_side must be 1..=1024");
        }
        if self.cell_mm <= 0 {
            return bad("cell_mm must be positive");
        }
        if self.cell_mm > MAX_CELL_MM {
            return bad("cell_mm must be at most 1000000 (1 km)");
        }
        if self.cell_mm.checked_mul(i64::from(self.cells_per_side)).is_none() {
            return bad("cell_mm * cells_per_side overflows 64-bit millimetres");
        }
        if self.z_quantum_mm <= 0 {
            return bad("z_quantum_mm must be positive");
        }
        if self.z_quantum_mm > MAX_Z_QUANTUM_MM {
            return bad("z_quantum_mm must be at most 1000000 (1 km)");
        }
        if self.z_min_mm >= self.z_max_mm {
            return bad("z_min_mm must be below z_max_mm");
        }
        if self.z_min_mm < -MAX_Z_MM || self.z_max_mm > MAX_Z_MM {
            return bad("z_min_mm and z_max_mm must be within +-1000000000000 mm");
        }
        if self.z_min_mm % self.z_quantum_mm != 0 || self.z_max_mm % self.z_quantum_mm != 0 {
            return bad("z_min_mm and z_max_mm must be multiples of z_quantum_mm");
        }
        let lo = self.z_min_mm / self.z_quantum_mm;
        let hi = self.z_max_mm / self.z_quantum_mm;
        if lo <= i64::from(i16::MIN) || hi > i64::from(i16::MAX) {
            return bad("z range does not fit the stored 16-bit increments");
        }
        Ok(())
    }

    /// Samples along one side of a chunk (`C + 1`).
    pub fn samples_per_side(&self) -> usize {
        self.cells_per_side as usize + 1
    }
    /// Samples in one chunk.
    pub fn samples_per_chunk(&self) -> usize {
        self.samples_per_side() * self.samples_per_side()
    }
    /// Side length of a chunk.
    ///
    /// Saturates for a spec that fails [`ChunkSpec::validate`] (which rejects
    /// any spec whose chunk size overflows).
    pub fn chunk_size_mm(&self) -> i64 {
        i64::from(self.cells_per_side).saturating_mul(self.cell_mm)
    }
    /// Position of a sample; `None` if it does not fit 64-bit millimetres.
    pub fn checked_sample_pos(&self, s: SampleIx) -> Option<PointMm> {
        Some(PointMm::new(s.i.checked_mul(self.cell_mm)?, s.j.checked_mul(self.cell_mm)?))
    }
    /// Position of a sample. Saturates instead of overflowing for a sample
    /// index outside any real terrain; see [`ChunkSpec::checked_sample_pos`].
    pub fn sample_pos(&self, s: SampleIx) -> PointMm {
        PointMm::new(s.i.saturating_mul(self.cell_mm), s.j.saturating_mul(self.cell_mm))
    }
    /// The sample at or immediately south-west of `p`.
    pub fn sample_floor(&self, p: PointMm) -> SampleIx {
        SampleIx::new(div_floor(p.x_mm, self.cell_mm), div_floor(p.y_mm, self.cell_mm))
    }
    /// The sample nearest to `p` (ties go east/north).
    pub fn sample_nearest(&self, p: PointMm) -> SampleIx {
        let half = self.cell_mm / 2;
        SampleIx::new(
            div_floor(p.x_mm.saturating_add(half), self.cell_mm),
            div_floor(p.y_mm.saturating_add(half), self.cell_mm),
        )
    }
    /// The chunk whose half-open area contains `p`, or `None` if its index
    /// does not fit a [`ChunkIx`] (a point about `2^31` chunks or more from
    /// the origin). Never wraps onto a different chunk.
    pub fn chunk_of_point_checked(&self, p: PointMm) -> Option<ChunkIx> {
        let size = i64::from(self.cells_per_side).checked_mul(self.cell_mm).filter(|s| *s > 0)?;
        Some(ChunkIx::new(
            i32::try_from(div_floor(p.x_mm, size)).ok()?,
            i32::try_from(div_floor(p.y_mm, size)).ok()?,
        ))
    }
    /// The chunk whose half-open area contains `p`. For a point whose chunk
    /// index does not fit a [`ChunkIx`] the index **saturates** to
    /// `i32::MIN` / `i32::MAX` (it never wraps onto a loaded chunk); use
    /// [`ChunkSpec::chunk_of_point_checked`] to detect that case.
    pub fn chunk_of_point(&self, p: PointMm) -> ChunkIx {
        let size = self.chunk_size_mm();
        let sat = |v: i64| i32::try_from(v).unwrap_or(if v < 0 { i32::MIN } else { i32::MAX });
        ChunkIx::new(sat(div_floor(p.x_mm, size)), sat(div_floor(p.y_mm, size)))
    }
    /// South-west sample of a chunk.
    pub fn chunk_origin_sample(&self, c: ChunkIx) -> SampleIx {
        let n = i64::from(self.cells_per_side);
        SampleIx::new(i64::from(c.cx) * n, i64::from(c.cy) * n)
    }
    /// Area covered by a chunk.
    pub fn chunk_rect(&self, c: ChunkIx) -> RectMm {
        let size = self.chunk_size_mm();
        let min = PointMm::new(i64::from(c.cx) * size, i64::from(c.cy) * size);
        RectMm { min, max: PointMm::new(min.x_mm + size, min.y_mm + size) }
    }
    /// Every chunk that stores sample `s`: one, two (edge) or four (corner).
    ///
    /// A chunk whose index does not fit a [`ChunkIx`] cannot exist, so it is
    /// never listed: a sample far outside the representable lattice has no
    /// owners (never a wrapped, aliased one).
    pub fn owners(&self, s: SampleIx) -> Vec<ChunkIx> {
        let n = i64::from(self.cells_per_side);
        if n == 0 {
            return Vec::new();
        }
        let axis = |v: i64| -> (i64, Option<i64>) {
            let hi = div_floor(v, n);
            if rem_floor(v, n) == 0 { (hi, Some(hi - 1)) } else { (hi, None) }
        };
        let (cx, cx2) = axis(s.i);
        let (cy, cy2) = axis(s.j);
        let mut out = Vec::with_capacity(4);
        for x in [Some(cx), cx2].into_iter().flatten() {
            let Ok(x) = i32::try_from(x) else { continue };
            for y in [Some(cy), cy2].into_iter().flatten() {
                let Ok(y) = i32::try_from(y) else { continue };
                out.push(ChunkIx::new(x, y));
            }
        }
        out.sort();
        out
    }
    /// Index of `s` inside chunk `c`'s sample array, if `c` stores it.
    /// Layout is row-major with the **south row first**: `index = j_local * (C+1) + i_local`.
    pub fn local_index(&self, c: ChunkIx, s: SampleIx) -> Option<usize> {
        let o = self.chunk_origin_sample(c);
        let n = i64::from(self.cells_per_side);
        let (li, lj) = (s.i.checked_sub(o.i)?, s.j.checked_sub(o.j)?);
        if (0..=n).contains(&li) && (0..=n).contains(&lj) {
            Some(lj as usize * self.samples_per_side() + li as usize)
        } else {
            None
        }
    }
    /// Height of a stored quantum, millimetres.
    pub fn q_to_mm(&self, q: i16) -> i64 {
        i64::from(q) * self.z_quantum_mm
    }
    /// Convert an exact multiple of the increment to quanta, checking range.
    pub fn mm_to_q(&self, height_mm: i64) -> Result<i16, TerrainError> {
        if height_mm % self.z_quantum_mm != 0 {
            return Err(TerrainError::NotOnQuantum { height_mm, z_quantum_mm: self.z_quantum_mm });
        }
        self.check_range(height_mm)?;
        Ok((height_mm / self.z_quantum_mm) as i16)
    }
    /// Round any height to the nearest increment (ties away from zero), checking range.
    pub fn mm_to_q_round(&self, height_mm: i64) -> Result<i16, TerrainError> {
        let q = crate::geom::mul_div_round(height_mm, 1, self.z_quantum_mm);
        let snapped = q * self.z_quantum_mm;
        self.check_range(snapped)?;
        Ok(q as i16)
    }
    fn check_range(&self, height_mm: i64) -> Result<(), TerrainError> {
        if height_mm < self.z_min_mm || height_mm > self.z_max_mm {
            Err(TerrainError::HeightOutOfRange {
                height_mm,
                z_min_mm: self.z_min_mm,
                z_max_mm: self.z_max_mm,
            })
        } else {
            Ok(())
        }
    }
}

/// One chunk of samples (see [`ChunkSpec::local_index`] for the layout).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunk {
    pub heights_q: Vec<i16>,
}

impl Chunk {
    /// A chunk with every sample at the same height.
    pub fn flat(spec: &ChunkSpec, q: i16) -> Self {
        Self { heights_q: vec![q; spec.samples_per_chunk()] }
    }
    /// On-disk form: `i16` little-endian, south row first.
    pub fn to_le_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.heights_q.len() * 2);
        for q in &self.heights_q {
            out.extend_from_slice(&q.to_le_bytes());
        }
        out
    }
    /// Parse the on-disk form, checking the length against `spec`.
    pub fn from_le_bytes(spec: &ChunkSpec, chunk: ChunkIx, bytes: &[u8]) -> Result<Self, TerrainError> {
        let expected = spec.samples_per_chunk();
        if bytes.len() != expected * 2 {
            return Err(TerrainError::WrongChunkLength { chunk, expected, found: bytes.len() / 2 });
        }
        let heights_q = bytes.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
        Ok(Self { heights_q })
    }
}

/// A rectangular block of samples copied out of the terrain, e.g. the bounded
/// neighbourhood handed to the physics scene.
///
/// Deserialising checks `heights_q.len() == cols * rows`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "HeightPatchRaw")]
pub struct HeightPatch {
    /// South-west sample of the patch.
    pub origin: SampleIx,
    /// Samples west to east.
    pub cols: u32,
    /// Samples south to north.
    pub rows: u32,
    /// Row-major, south row first. [`MISSING_Q`] where no chunk is loaded.
    pub heights_q: Vec<i16>,
}

/// The wire shape of a [`HeightPatch`], before its length is checked.
#[derive(Deserialize)]
struct HeightPatchRaw {
    origin: SampleIx,
    cols: u32,
    rows: u32,
    heights_q: Vec<i16>,
}

impl TryFrom<HeightPatchRaw> for HeightPatch {
    type Error = String;
    fn try_from(raw: HeightPatchRaw) -> Result<Self, String> {
        let expected = u64::from(raw.cols) * u64::from(raw.rows);
        if raw.heights_q.len() as u64 != expected {
            return Err(format!(
                "height patch heights_q has {} samples, but cols {} x rows {} need {expected}",
                raw.heights_q.len(),
                raw.cols,
                raw.rows
            ));
        }
        Ok(HeightPatch { origin: raw.origin, cols: raw.cols, rows: raw.rows, heights_q: raw.heights_q })
    }
}

impl HeightPatch {
    /// Height at local `(col, row)`. `None` outside the patch, where no chunk
    /// was loaded, or if `heights_q` is shorter than `cols * rows`.
    pub fn get(&self, col: u32, row: u32) -> Option<i16> {
        if col < self.cols && row < self.rows {
            let q = *self.heights_q.get(row as usize * self.cols as usize + col as usize)?;
            (q != MISSING_Q).then_some(q)
        } else {
            None
        }
    }
    /// Number of samples that are present.
    pub fn present_count(&self) -> usize {
        self.heights_q.iter().filter(|q| **q != MISSING_Q).count()
    }
}

/// The terrain of an exercise: a spec and its loaded chunks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Terrain {
    spec: ChunkSpec,
    chunks: BTreeMap<ChunkIx, Chunk>,
}

impl Terrain {
    /// An empty terrain. Fails if the spec is unusable.
    pub fn new(spec: ChunkSpec) -> Result<Self, TerrainError> {
        spec.validate()?;
        Ok(Self { spec, chunks: BTreeMap::new() })
    }

    pub fn spec(&self) -> &ChunkSpec {
        &self.spec
    }

    /// Add or replace a chunk after checking its length and value range.
    pub fn insert_chunk(&mut self, ix: ChunkIx, chunk: Chunk) -> Result<(), TerrainError> {
        let expected = self.spec.samples_per_chunk();
        if chunk.heights_q.len() != expected {
            return Err(TerrainError::WrongChunkLength { chunk: ix, expected, found: chunk.heights_q.len() });
        }
        if chunk.heights_q.contains(&MISSING_Q) {
            return Err(TerrainError::ReservedValue { chunk: ix });
        }
        for q in &chunk.heights_q {
            self.spec.check_range(self.spec.q_to_mm(*q))?;
        }
        self.chunks.insert(ix, chunk);
        Ok(())
    }

    pub fn chunk(&self, ix: ChunkIx) -> Option<&Chunk> {
        self.chunks.get(&ix)
    }
    pub fn has_chunk(&self, ix: ChunkIx) -> bool {
        self.chunks.contains_key(&ix)
    }
    /// Loaded chunk indices in ascending order.
    pub fn chunk_ids(&self) -> impl Iterator<Item = ChunkIx> + '_ {
        self.chunks.keys().copied()
    }
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// Bounding rectangle of all loaded chunks, if any.
    pub fn bounds(&self) -> Option<RectMm> {
        self.chunks.keys().map(|c| self.spec.chunk_rect(*c)).reduce(|a, b| a.union(&b))
    }

    /// Stored height at a sample, in quanta.
    pub fn height_q(&self, s: SampleIx) -> Option<i16> {
        for c in self.spec.owners(s) {
            if let Some(chunk) = self.chunks.get(&c) {
                let idx = self.spec.local_index(c, s)?;
                return chunk.heights_q.get(idx).copied();
            }
        }
        None
    }

    /// Stored height at a sample, in millimetres.
    pub fn height_mm(&self, s: SampleIx) -> Option<i64> {
        self.height_q(s).map(|q| self.spec.q_to_mm(q))
    }

    /// Set a sample in **every** loaded chunk that owns it; returns the old value.
    pub fn set_height_q(&mut self, s: SampleIx, q: i16) -> Result<i16, TerrainError> {
        if q == MISSING_Q {
            return Err(TerrainError::HeightOutOfRange {
                height_mm: self.spec.q_to_mm(q),
                z_min_mm: self.spec.z_min_mm,
                z_max_mm: self.spec.z_max_mm,
            });
        }
        self.spec.check_range(self.spec.q_to_mm(q))?;
        let mut old = None;
        for c in self.spec.owners(s) {
            if let Some(chunk) = self.chunks.get_mut(&c)
                && let Some(idx) = self.spec.local_index(c, s)
                && let Some(slot) = chunk.heights_q.get_mut(idx)
            {
                old.get_or_insert(*slot);
                *slot = q;
            }
        }
        old.ok_or(TerrainError::SampleNotLoaded { i: s.i, j: s.j })
    }

    /// Chunks that store sample `s` and are loaded (these need re-upload after an edit).
    pub fn loaded_owners(&self, s: SampleIx) -> Vec<ChunkIx> {
        self.spec.owners(s).into_iter().filter(|c| self.chunks.contains_key(c)).collect()
    }

    /// Bilinear height at any point, millimetres, computed in exact integer
    /// arithmetic and rounded to nearest. Equals the stored height on sample
    /// nodes. `None` if a needed sample is not loaded (including a point so
    /// far out that its samples cannot exist); never panics.
    pub fn height_mm_at(&self, p: PointMm) -> Option<i64> {
        let cell = self.spec.cell_mm;
        let s0 = self.spec.sample_floor(p);
        let fx = rem_floor(p.x_mm, cell);
        let fy = rem_floor(p.y_mm, cell);
        let (wx0, wx1) = (i128::from(cell - fx), i128::from(fx));
        let (wy0, wy1) = (i128::from(cell - fy), i128::from(fy));
        let mut acc: i128 = 0;
        for (di, dj, w) in [(0, 0, wx0 * wy0), (1, 0, wx1 * wy0), (0, 1, wx0 * wy1), (1, 1, wx1 * wy1)] {
            if w == 0 {
                continue; // a zero-weight neighbour need not be loaded
            }
            let h = self.height_mm(SampleIx::new(s0.i.checked_add(di)?, s0.j.checked_add(dj)?))?;
            acc += i128::from(h) * w;
        }
        let denom = i128::from(cell) * i128::from(cell);
        let rounded = if acc >= 0 { (acc + denom / 2) / denom } else { -((-acc + denom / 2) / denom) };
        Some(rounded as i64)
    }

    /// Copy a rectangular block of samples (`cols` west→east, `rows` south→north).
    ///
    /// Fails with [`TerrainError::PatchTooLarge`] above [`MAX_PATCH_SAMPLES`]
    /// samples. Samples that are not loaded (or whose index would overflow)
    /// are [`MISSING_Q`].
    pub fn try_extract_patch(&self, origin: SampleIx, cols: u32, rows: u32) -> Result<HeightPatch, TerrainError> {
        let total = u64::from(cols) * u64::from(rows);
        if total > MAX_PATCH_SAMPLES as u64 {
            return Err(TerrainError::PatchTooLarge { cols, rows, max: MAX_PATCH_SAMPLES });
        }
        let mut heights_q = Vec::with_capacity(total as usize);
        for r in 0..rows {
            for c in 0..cols {
                let s = origin
                    .i
                    .checked_add(i64::from(c))
                    .zip(origin.j.checked_add(i64::from(r)))
                    .map(|(i, j)| SampleIx::new(i, j));
                heights_q.push(s.and_then(|s| self.height_q(s)).unwrap_or(MISSING_Q));
            }
        }
        Ok(HeightPatch { origin, cols, rows, heights_q })
    }

    /// Like [`Terrain::try_extract_patch`], but a request above
    /// [`MAX_PATCH_SAMPLES`] samples yields an **empty** patch (`cols == 0`,
    /// `rows == 0`, no samples) instead of attempting the allocation.
    pub fn extract_patch(&self, origin: SampleIx, cols: u32, rows: u32) -> HeightPatch {
        self.try_extract_patch(origin, cols, rows)
            .unwrap_or(HeightPatch { origin, cols: 0, rows: 0, heights_q: Vec::new() })
    }

    /// Check every shared sample has the same value in all loaded owners.
    pub fn verify_seams(&self) -> Result<(), TerrainError> {
        let n = i64::from(self.spec.cells_per_side);
        for (&c, chunk) in &self.chunks {
            let o = self.spec.chunk_origin_sample(c);
            for lj in 0..=n {
                for li in 0..=n {
                    if li != 0 && li != n && lj != 0 && lj != n {
                        continue; // interior samples have one owner
                    }
                    let s = SampleIx::new(o.i + li, o.j + lj);
                    let here = chunk.heights_q[lj as usize * self.spec.samples_per_side() + li as usize];
                    for other in self.spec.owners(s) {
                        if other == c {
                            continue;
                        }
                        if let Some(oc) = self.chunks.get(&other) {
                            let Some(there) = self.spec.local_index(other, s).and_then(|i| oc.heights_q.get(i)).copied()
                            else {
                                continue;
                            };
                            if there != here {
                                return Err(TerrainError::SeamMismatch {
                                    i: s.i,
                                    j: s.j,
                                    a: c,
                                    a_q: here,
                                    b: other,
                                    b_q: there,
                                });
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// SHA-256 of one chunk's on-disk bytes.
    pub fn chunk_hash(&self, ix: ChunkIx) -> Option<String> {
        self.chunks.get(&ix).map(|c| sha256_hex(&c.to_le_bytes()))
    }

    /// Hash of the whole terrain: the spec, then every loaded chunk in index order.
    /// Restoring every sample restores this hash exactly.
    pub fn terrain_hash(&self) -> String {
        let mut d = LineDigest::new();
        d.push_line(&to_canonical_bytes(&self.spec).expect("spec is integer-only"));
        for (ix, chunk) in &self.chunks {
            let line = format!("{},{}:{}", ix.cx, ix.cy, sha256_hex(&chunk.to_le_bytes()));
            d.push_line(line.as_bytes());
        }
        d.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> ChunkSpec {
        ChunkSpec { cells_per_side: 4, cell_mm: 16_000, z_quantum_mm: 100, z_min_mm: -500_000, z_max_mm: 3_000_000 }
    }

    /// Two east-west neighbours whose samples follow h = 10*i + 100*j quanta.
    fn two_chunks() -> Terrain {
        let sp = spec();
        let mut t = Terrain::new(sp).unwrap();
        for cx in 0..2 {
            let c = ChunkIx::new(cx, 0);
            let o = sp.chunk_origin_sample(c);
            let mut h = Vec::new();
            for lj in 0..=4 {
                for li in 0..=4 {
                    h.push((10 * (o.i + li) + 100 * (o.j + lj)) as i16);
                }
            }
            t.insert_chunk(c, Chunk { heights_q: h }).unwrap();
        }
        t
    }

    #[test]
    fn spec_validation_names_the_problem() {
        let mut s = spec();
        s.cell_mm = 0;
        assert!(matches!(s.validate(), Err(TerrainError::InvalidSpec(m)) if m.contains("cell_mm")));
        let mut s = spec();
        s.z_min_mm = 5; // not a multiple of the quantum
        assert!(matches!(s.validate(), Err(TerrainError::InvalidSpec(m)) if m.contains("multiples")));
        let mut s = spec();
        s.z_max_mm = 40_000_000; // does not fit i16 quanta
        assert!(matches!(s.validate(), Err(TerrainError::InvalidSpec(m)) if m.contains("16-bit")));
        assert!(spec().validate().is_ok());
    }

    #[test]
    fn orientation_x_is_east_and_y_is_north() {
        let sp = spec();
        assert_eq!(sp.sample_pos(SampleIx::new(3, 0)), PointMm::new(48_000, 0));
        assert_eq!(sp.sample_pos(SampleIx::new(0, 3)), PointMm::new(0, 48_000));
        // local index: south row first, west to east within a row
        let c = ChunkIx::new(0, 0);
        assert_eq!(sp.local_index(c, SampleIx::new(0, 0)), Some(0));
        assert_eq!(sp.local_index(c, SampleIx::new(4, 0)), Some(4));
        assert_eq!(sp.local_index(c, SampleIx::new(0, 1)), Some(5));
        assert_eq!(sp.local_index(c, SampleIx::new(4, 4)), Some(24));
        assert_eq!(sp.local_index(c, SampleIx::new(5, 0)), None);
    }

    #[test]
    fn owners_interior_edge_and_corner() {
        let sp = spec();
        assert_eq!(sp.owners(SampleIx::new(1, 1)), vec![ChunkIx::new(0, 0)]);
        assert_eq!(sp.owners(SampleIx::new(4, 1)), vec![ChunkIx::new(0, 0), ChunkIx::new(1, 0)]);
        assert_eq!(
            sp.owners(SampleIx::new(4, 4)),
            vec![ChunkIx::new(0, 0), ChunkIx::new(0, 1), ChunkIx::new(1, 0), ChunkIx::new(1, 1)]
        );
        // negative side of the origin
        assert_eq!(sp.owners(SampleIx::new(-1, 1)), vec![ChunkIx::new(-1, 0)]);
        assert_eq!(sp.owners(SampleIx::new(0, 1)), vec![ChunkIx::new(-1, 0), ChunkIx::new(0, 0)]);
    }

    #[test]
    fn chunk_of_point_uses_half_open_areas() {
        let sp = spec(); // chunk size 64 m
        assert_eq!(sp.chunk_of_point(PointMm::from_m(0, 0)), ChunkIx::new(0, 0));
        assert_eq!(sp.chunk_of_point(PointMm::new(63_999, 0)), ChunkIx::new(0, 0));
        assert_eq!(sp.chunk_of_point(PointMm::from_m(64, 0)), ChunkIx::new(1, 0));
        assert_eq!(sp.chunk_of_point(PointMm::new(-1, -1)), ChunkIx::new(-1, -1));
    }

    #[test]
    fn stored_heights_read_back_and_seams_agree() {
        let t = two_chunks();
        assert_eq!(t.height_q(SampleIx::new(0, 0)), Some(0));
        assert_eq!(t.height_q(SampleIx::new(4, 2)), Some(240)); // shared edge
        assert_eq!(t.height_q(SampleIx::new(8, 4)), Some(480));
        assert_eq!(t.height_q(SampleIx::new(9, 0)), None);
        assert_eq!(t.height_mm(SampleIx::new(4, 2)), Some(24_000));
        t.verify_seams().unwrap();
    }

    #[test]
    fn set_height_writes_every_owner_and_keeps_seams() {
        let mut t = two_chunks();
        let edge = SampleIx::new(4, 2);
        let old = t.set_height_q(edge, 999).unwrap();
        assert_eq!(old, 240);
        assert_eq!(t.chunk(ChunkIx::new(0, 0)).unwrap().heights_q[spec().local_index(ChunkIx::new(0, 0), edge).unwrap()], 999);
        assert_eq!(t.chunk(ChunkIx::new(1, 0)).unwrap().heights_q[spec().local_index(ChunkIx::new(1, 0), edge).unwrap()], 999);
        t.verify_seams().unwrap();
        assert_eq!(t.loaded_owners(edge), vec![ChunkIx::new(0, 0), ChunkIx::new(1, 0)]);
        assert_eq!(
            t.set_height_q(SampleIx::new(50, 50), 1),
            Err(TerrainError::SampleNotLoaded { i: 50, j: 50 })
        );
    }

    #[test]
    fn a_broken_seam_is_reported_with_both_chunks() {
        let mut t = two_chunks();
        // Corrupt one copy of a shared sample directly.
        let c1 = ChunkIx::new(1, 0);
        let idx = spec().local_index(c1, SampleIx::new(4, 0)).unwrap();
        let mut broken = t.chunk(c1).unwrap().clone();
        broken.heights_q[idx] += 1;
        t.insert_chunk(c1, broken).unwrap();
        assert!(matches!(t.verify_seams(), Err(TerrainError::SeamMismatch { i: 4, j: 0, .. })));
    }

    #[test]
    fn edit_then_undo_restores_the_terrain_hash() {
        let mut t = two_chunks();
        let before = t.terrain_hash();
        let before_chunk = t.chunk_hash(ChunkIx::new(1, 0)).unwrap();
        let s = SampleIx::new(4, 3);
        let old = t.set_height_q(s, 1234).unwrap();
        assert_ne!(t.terrain_hash(), before);
        t.set_height_q(s, old).unwrap();
        assert_eq!(t.terrain_hash(), before);
        assert_eq!(t.chunk_hash(ChunkIx::new(1, 0)).unwrap(), before_chunk);
    }

    #[test]
    fn bilinear_is_exact_on_nodes_and_linear_between() {
        let t = two_chunks(); // h_q = 10 i + 100 j  ->  h_mm = 1000 i + 10000 j
        assert_eq!(t.height_mm_at(PointMm::new(16_000, 32_000)), Some(21_000)); // node (1,2)
        assert_eq!(t.height_mm_at(PointMm::new(24_000, 32_000)), Some(21_500)); // halfway east
        assert_eq!(t.height_mm_at(PointMm::new(16_000, 40_000)), Some(26_000)); // halfway north
        assert_eq!(t.height_mm_at(PointMm::new(24_000, 40_000)), Some(26_500)); // cell centre
        // East edge of the loaded area: the zero-weight neighbours are not required.
        assert_eq!(t.height_mm_at(PointMm::new(128_000, 0)), Some(8_000));
        assert_eq!(t.height_mm_at(PointMm::new(128_001, 0)), None);
    }

    #[test]
    fn height_boundaries_are_enforced() {
        let sp = spec();
        assert_eq!(sp.mm_to_q(24_000), Ok(240));
        assert_eq!(sp.mm_to_q(24_050), Err(TerrainError::NotOnQuantum { height_mm: 24_050, z_quantum_mm: 100 }));
        assert_eq!(sp.mm_to_q_round(24_050), Ok(241));
        assert_eq!(sp.mm_to_q_round(24_049), Ok(240));
        assert_eq!(sp.mm_to_q(sp.z_max_mm), Ok(30_000));
        assert!(matches!(sp.mm_to_q(sp.z_max_mm + 100), Err(TerrainError::HeightOutOfRange { .. })));
        assert!(matches!(sp.mm_to_q(sp.z_min_mm - 100), Err(TerrainError::HeightOutOfRange { .. })));
        let mut t = two_chunks();
        assert!(matches!(t.set_height_q(SampleIx::new(1, 1), i16::MAX), Err(TerrainError::HeightOutOfRange { .. })));
        assert!(matches!(t.set_height_q(SampleIx::new(1, 1), MISSING_Q), Err(TerrainError::HeightOutOfRange { .. })));
    }

    #[test]
    fn chunk_bytes_round_trip_and_length_is_checked() {
        let t = two_chunks();
        let c = ChunkIx::new(1, 0);
        let bytes = t.chunk(c).unwrap().to_le_bytes();
        assert_eq!(bytes.len(), 25 * 2);
        assert_eq!(&Chunk::from_le_bytes(&spec(), c, &bytes).unwrap(), t.chunk(c).unwrap());
        assert_eq!(
            Chunk::from_le_bytes(&spec(), c, &bytes[..48]),
            Err(TerrainError::WrongChunkLength { chunk: c, expected: 25, found: 24 })
        );
    }

    #[test]
    fn patch_extraction_marks_unloaded_samples() {
        let t = two_chunks();
        let p = t.extract_patch(SampleIx::new(7, 3), 3, 3);
        assert_eq!(p.get(0, 0), Some(370)); // (7,3)
        assert_eq!(p.get(1, 1), Some(480)); // (8,4)
        assert_eq!(p.get(2, 0), None); // (9,3) not loaded
        assert_eq!(p.get(0, 2), None); // (7,5) not loaded
        assert_eq!(p.present_count(), 4);
    }

    #[test]
    fn file_stems_are_stable_and_unique() {
        assert_eq!(ChunkIx::new(12, -3).file_stem(), "c+0012_-0003");
        assert_eq!(ChunkIx::new(0, 0).file_stem(), "c+0000_+0000");
        let mut stems = std::collections::BTreeSet::new();
        for cx in -12..=12 {
            for cy in -12..=12 {
                assert!(stems.insert(ChunkIx::new(cx, cy).file_stem()), "stem collision at ({cx}, {cy})");
            }
        }
        // Lexical order of stems is NOT index order ('+' sorts before '-'):
        // sort by ChunkIx when order matters.
        assert!(ChunkIx::new(1, 0).file_stem() < ChunkIx::new(-1, 0).file_stem());
        assert!(ChunkIx::new(-1, 0) < ChunkIx::new(1, 0));
    }

    /// x such that the chunk index is exactly 2^32 (wraps to 0 under `as i32`).
    fn wrapping_x(sp: &ChunkSpec) -> i64 {
        (1i64 << 32) * sp.chunk_size_mm() + 1_000
    }

    #[test]
    fn far_away_points_never_alias_a_loaded_chunk_or_panic() {
        let sp = spec();
        let mut t = Terrain::new(sp).unwrap();
        t.insert_chunk(ChunkIx::new(0, 0), Chunk::flat(&sp, 10)).unwrap();
        let x = wrapping_x(&sp);
        assert_eq!(t.height_mm_at(PointMm::new(x, 1_000)), None);
        assert_ne!(sp.chunk_of_point(PointMm::new(x, 0)), ChunkIx::new(0, 0));
        assert_eq!(sp.chunk_of_point_checked(PointMm::new(x, 0)), None);
        assert_eq!(sp.chunk_of_point_checked(PointMm::new(1_000, -1)), Some(ChunkIx::new(0, -1)));
        // Saturation, not wrap, at both ends.
        assert_eq!(sp.chunk_of_point(PointMm::new(i64::MAX, i64::MIN)), ChunkIx::new(i32::MAX, i32::MIN));
        // The matching sample indices have no owners, so reads and writes fail cleanly.
        let s = SampleIx::new(1i64 << 34, 0);
        assert!(sp.owners(s).is_empty());
        assert_eq!(t.height_q(s), None);
        assert_eq!(t.height_mm(s), None);
        assert_eq!(t.set_height_q(s, 5), Err(TerrainError::SampleNotLoaded { i: s.i, j: s.j }));
        assert!(t.loaded_owners(s).is_empty());
        for s in [SampleIx::new(i64::MAX, i64::MAX), SampleIx::new(i64::MIN, i64::MIN)] {
            assert!(sp.owners(s).is_empty());
            assert_eq!(t.height_q(s), None);
        }
        for p in [PointMm::new(i64::MAX, i64::MAX), PointMm::new(i64::MIN, i64::MIN), PointMm::new(i64::MAX, 0)] {
            assert_eq!(t.height_mm_at(p), None);
        }
        // A sample at the very edge of the representable lattice keeps its one real owner.
        let edge = SampleIx::new((i64::from(i32::MAX) + 1) * 4, 1);
        assert_eq!(sp.owners(edge), vec![ChunkIx::new(i32::MAX, 0)]);
    }

    #[test]
    fn spec_validation_rejects_overflowing_and_absurd_values() {
        let ok = spec();
        let bad = |f: &dyn Fn(&mut ChunkSpec), needle: &str| {
            let mut s = ok;
            f(&mut s);
            assert!(matches!(s.validate(), Err(TerrainError::InvalidSpec(m)) if m.contains(needle)), "{needle}: {s:?}");
        };
        bad(&|s| s.cell_mm = i64::MAX / 2, "cell_mm");
        bad(&|s| s.cell_mm = MAX_CELL_MM + 1, "cell_mm");
        bad(
            &|s| {
                s.cell_mm = i64::MAX;
                s.cells_per_side = 1024;
            },
            "cell_mm",
        );
        bad(&|s| s.z_quantum_mm = MAX_Z_QUANTUM_MM + 1, "z_quantum_mm");
        bad(
            &|s| {
                s.z_quantum_mm = 1 << 62;
                s.z_min_mm = -(1 << 62);
                s.z_max_mm = 0;
            },
            "z_quantum_mm",
        );
        bad(&|s| s.z_min_mm = -MAX_Z_MM - 100, "z_min_mm");
        // The limits themselves are accepted.
        let mut s = ok;
        s.cell_mm = MAX_CELL_MM;
        s.z_quantum_mm = MAX_Z_QUANTUM_MM;
        s.z_min_mm = -MAX_Z_QUANTUM_MM * 32_000;
        s.z_max_mm = MAX_Z_QUANTUM_MM * 32_000;
        s.validate().unwrap();
        assert!(Terrain::new(s).is_ok());
        // A huge quantum can no longer make q_to_mm wrap: every stored height is range-checked.
        let q = MAX_Z_QUANTUM_MM;
        let sp = ChunkSpec { cells_per_side: 1, cell_mm: 1000, z_quantum_mm: q, z_min_mm: -q, z_max_mm: 0 };
        let mut t = Terrain::new(sp).unwrap();
        assert!(matches!(
            t.insert_chunk(ChunkIx::new(0, 0), Chunk { heights_q: vec![4; 4] }),
            Err(TerrainError::HeightOutOfRange { .. })
        ));
    }

    #[test]
    fn height_patch_deserialisation_checks_its_shape() {
        let good = r#"{"origin":{"i":0,"j":0},"cols":2,"rows":2,"heights_q":[1,2,3,4]}"#;
        let p: HeightPatch = serde_json::from_str(good).unwrap();
        assert_eq!(p.get(1, 1), Some(4));
        assert_eq!(serde_json::from_str::<HeightPatch>(&serde_json::to_string(&p).unwrap()).unwrap(), p);
        for bad in [
            r#"{"origin":{"i":0,"j":0},"cols":4,"rows":4,"heights_q":[1,2,3]}"#,
            r#"{"origin":{"i":0,"j":0},"cols":1,"rows":1,"heights_q":[1,2]}"#,
            r#"{"origin":{"i":0,"j":0},"cols":4294967295,"rows":4294967295,"heights_q":[]}"#,
        ] {
            let err = serde_json::from_str::<HeightPatch>(bad).unwrap_err().to_string();
            assert!(err.contains("heights_q"), "{err}");
        }
        // A hand-built inconsistent patch cannot panic `get` either.
        let short = HeightPatch { origin: SampleIx::new(0, 0), cols: 4, rows: 4, heights_q: vec![1, 2, 3] };
        assert_eq!(short.get(3, 3), None);
        assert_eq!(short.get(0, 0), Some(1));
    }

    #[test]
    fn oversized_patches_are_refused_without_allocating() {
        let t = Terrain::new(spec()).unwrap();
        let o = SampleIx::new(0, 0);
        assert_eq!(
            t.try_extract_patch(o, u32::MAX, u32::MAX),
            Err(TerrainError::PatchTooLarge { cols: u32::MAX, rows: u32::MAX, max: MAX_PATCH_SAMPLES })
        );
        assert!(t.try_extract_patch(o, 2049, 2049).is_err()); // 4_198_401 > 4_194_304
        let empty = t.extract_patch(o, u32::MAX, u32::MAX);
        assert_eq!((empty.cols, empty.rows, empty.heights_q.len()), (0, 0, 0));
        assert_eq!(empty.get(0, 0), None);
        // The limit itself is allowed (all samples missing here: nothing is loaded).
        let max = t.try_extract_patch(o, 2048, 2048).unwrap();
        assert_eq!(max.heights_q.len(), MAX_PATCH_SAMPLES);
        assert_eq!(max.present_count(), 0);
        // Origins at the i64 limits give missing samples, not an overflow.
        let edge = t.extract_patch(SampleIx::new(i64::MAX - 1, i64::MAX - 1), 4, 4);
        assert_eq!(edge.present_count(), 0);
    }

    #[test]
    fn extreme_samples_do_not_overflow_helpers() {
        let sp = spec();
        assert_eq!(sp.checked_sample_pos(SampleIx::new(i64::MAX, 0)), None);
        assert_eq!(sp.checked_sample_pos(SampleIx::new(3, -2)), Some(PointMm::new(48_000, -32_000)));
        assert_eq!(sp.sample_pos(SampleIx::new(i64::MAX, i64::MIN)), PointMm::new(i64::MAX, i64::MIN));
        let _ = sp.sample_nearest(PointMm::new(i64::MAX, i64::MAX));
        assert_eq!(sp.local_index(ChunkIx::new(0, 0), SampleIx::new(i64::MIN, i64::MAX)), None);
    }
}
