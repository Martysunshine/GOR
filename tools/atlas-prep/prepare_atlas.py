#!/usr/bin/env python3
"""Build the offline atlas pack ``assets/atlas/ukraine-region``.

One-time data preprocessing. Run from anywhere:

    tools\\atlas-prep\\.venv\\Scripts\\python tools\\atlas-prep\\prepare_atlas.py

Inputs (downloaded once into ``tools/atlas-prep/cache/``, which is git-ignored):

* Natural Earth v5.1.2 GeoJSON (country outlines in three boundary variants,
  lakes, river centre lines, populated places, Ukrainian oblasts from admin-1,
  highways from roads) - public domain.
* Copernicus DEM GLO-90, coarsest internal overview of every 1x1 degree COG in
  the bounding box, read with HTTP range requests from the AWS Open Data bucket.

Outputs (deterministic bytes for a given cache): see README.md next to this file.
A re-run with a complete cache makes no network requests.
"""

from __future__ import annotations

import concurrent.futures
import hashlib
import http.client
import json
import math
import os
import re
import struct
import sys
import threading
import time
import unicodedata
import urllib.error
import urllib.request
import warnings
import zlib
from email.utils import parsedate_to_datetime
from pathlib import Path

# Do not let GDAL probe for sidecar files next to the remote COGs.
os.environ["GDAL_DISABLE_READDIR_ON_OPEN"] = "EMPTY_DIR"

import numpy as np
import rasterio
import rasterio.features
import shapely
from affine import Affine
from rasterio.errors import RasterioDeprecationWarning
from rasterio.io import FilePath
from shapely.geometry import LineString, Point, Polygon, box, shape

# FilePath is deprecated in favour of ``opener=`` but is the simplest thread-safe
# bridge between a Python range reader and GDAL in the pinned rasterio 1.5.2.
warnings.filterwarnings("ignore", category=RasterioDeprecationWarning)

# --------------------------------------------------------------------------------------
# Fixed parameters of the pack. Changing any of these changes the pack bytes.
# --------------------------------------------------------------------------------------

PACK_ID = "ukraine-region"
# Date on which the cache was filled. Baked into the manifest; the script refuses to
# run if the cache was downloaded on a different day (see check_retrieval_date).
RETRIEVED = "2026-11-28"
PACK_VERSION = "2026.11.29"
TITLE = "Ukraine and neighbouring countries — regional reference atlas"

WEST, EAST, SOUTH, NORTH = 13, 45, 43, 57
CELL_ARCSEC = 60
COLS = (EAST - WEST) * 3600 // CELL_ARCSEC  # 1920
ROWS = (NORTH - SOUTH) * 3600 // CELL_ARCSEC  # 840

# Ukraine detail relief: a finer grid over a Ukraine bounding box. Ukraine itself spans
# about 22.13-40.23 E and 44.38-52.38 N; the box adds a margin on every side. All four
# edges are whole multiples of 30 arc-seconds (and of 60, so each 60 arc-second cell is
# exactly four detail cells): 18.5 deg x 120 = 2220 columns, 8.6 deg x 120 = 1032 rows.
U_WEST, U_EAST, U_SOUTH, U_NORTH = 22.0, 40.5, 44.0, 52.6
U_CELL_ARCSEC = 30
U_COLS = round((U_EAST - U_WEST) * 3600 / U_CELL_ARCSEC)  # 2220
U_ROWS = round((U_NORTH - U_SOUTH) * 3600 / U_CELL_ARCSEC)  # 1032
NODATA = -32768
MASK_TILE = 1  # bit 0: source tile present and elevation finite
MASK_LAND = 2  # bit 1: cell centre inside Natural Earth land

COORD_SCALE = 10000
SIMPLIFY_TOLERANCE_DEG = 0.004

USER_AGENT = "atlas-prep/1.0"
WORKERS = 8
HTTP_TIMEOUT_S = 60
HTTP_ATTEMPTS = 6
RANGE_BLOCK = 16384

NE_VERSION = "5.1.2"
NE_DATE = "2022-05-13"
NE_COMMIT = "f1890d9f152c896d250a77557a5751a93d494776"
NE_BASE = "https://raw.githubusercontent.com/nvkelso/natural-earth-vector/v5.1.2/geojson/"
# sha256 of each file at tag v5.1.2 (checked on 2026-11-28 against the git blob ids of the
# tagged tree); a mismatch aborts the run.
NE_FILES = {
    "ne_10m_admin_0_countries": "239eec57ac17f100a11e2536cffc56752c318b50ae765b0918ff7aab4ce8f255",
    "ne_10m_admin_0_countries_pol": "4d8ef44ed174a06d678dc751bd0a29a4f36da310c3719a54dad88ad68855ed8f",
    "ne_10m_admin_0_countries_ukr": "28a1a17d7327cad576083d5122b867843f957468b1bb11168ded23fd5aea342e",
    "ne_10m_admin_1_states_provinces": "22d0e3ad85eb3e27f17cabf8ba2d50e554fbc27a87796ff891d958185da62fb5",
    "ne_10m_roads": "66a0c7b438e92fd124822cc5921cfa11042f48c294ade5e0f03f2c6640fd0248",
    "ne_10m_lakes": "2d036f53dedec578001c5c30c2959ee7d4eebc1306900fa4367c49929ec8f2d9",
    "ne_10m_populated_places_simple": "fd3fa867a320cbd5c5b6bb5bc550afeec2939fb2cef688e508007282a55ac42f",
    "ne_10m_rivers_lake_centerlines": "bb854a900ecbd3b408df46d5e16e3e0f974ba55993f9d8b5c26e855273c0905a",
}
COUNTRY_VARIANTS = [
    ("ukr", "ne_10m_admin_0_countries_ukr"),
    ("pol", "ne_10m_admin_0_countries_pol"),
    ("defacto", "ne_10m_admin_0_countries"),
]

DEM_BASE = "https://copernicus-dem-90m.s3.amazonaws.com/"
DEM_TILE_LIST_URL = DEM_BASE + "tileList.txt"
DEM_LICENCE_URL = (
    "https://dataspace.copernicus.eu/sites/default/files/media/files/2025-06/"
    "copernicus_contributing_mission_data_access_v2_cop_dem_licenses.pdf"
)
DEM_DOI = "10.5270/ESA-c5d3d65"

# Quoted character for character from "Licence for the use of the Copernicus
# WorldDEM(TM)-90" (COP-DEM-GLO-90-F), Article 6(b) and 6(c), in the PDF at
# DEM_LICENCE_URL (sha256 bb4a01dcd7f61acefa81c9ccd76af975e12096158169acf0d7b5c44c26c8701f,
# read 2026-11-28). U+2122 is the trade mark sign, U+00A9 the copyright sign.
DEM_CREDIT = (
    "produced using Copernicus WorldDEM™-90 © DLR e.V. 2010-2014 and © Airbus Defence "
    "and Space GmbH 2014-2018 provided under COPERNICUS by the European Union and ESA; "
    "all rights reserved"
)
DEM_NOTICE = (
    "The organisations in charge of the Copernicus programme by law or by delegation do "
    "not incur any liability for any use of the Copernicus WorldDEM™-90"
)

VARIANT_TEXT = {
    "ukr": (
        "Natural Earth Ukraine point-of-view layer: Crimea shown as part of Ukraine, as "
        "recognised by the UN General Assembly."
    ),
    "pol": (
        "Natural Earth Poland point-of-view layer: Crimea shown as part of Ukraine; Kosovo "
        "shown separately."
    ),
    "defacto": (
        "Natural Earth default layer: boundaries follow de facto control as of the May 2022 "
        "data; Crimea shown as part of Russia."
    ),
}
SOURCE_POLICY = (
    "Natural Earth's default layers show de facto boundaries according to who controls the "
    "territory."
)

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
CACHE = HERE / "cache"
NE_CACHE = CACHE / "natural_earth"
DEM_CACHE = CACHE / "dem"
TILE_CACHE = DEM_CACHE / "tiles"
OUT = REPO / "assets" / "atlas" / PACK_ID
# The pack is written here first and checked; only a pack that passes is copied to OUT.
STAGE = CACHE / "staging"


def log(msg: str = "") -> None:
    print(msg, flush=True)


_PHASE = [time.time()]


def lap() -> str:
    """Seconds since the previous call, for the progress log only."""
    now = time.time()
    elapsed, _PHASE[0] = now - _PHASE[0], now
    return f"{elapsed:.1f} s"


# --------------------------------------------------------------------------------------
# Network helpers (generic User-Agent, retries with exponential backoff, byte accounting)
# --------------------------------------------------------------------------------------


class Net:
    """Process-wide counters for payload bytes received in this run."""

    lock = threading.Lock()
    bytes_received = 0
    requests = 0

    @classmethod
    def add(cls, nbytes: int) -> None:
        with cls.lock:
            cls.bytes_received += nbytes
            cls.requests += 1


_TRANSIENT = (
    urllib.error.URLError,
    http.client.HTTPException,
    TimeoutError,
    ConnectionError,
    OSError,
)


def http_request(url: str, headers: dict | None = None, method: str = "GET"):
    """Return ``(status, headers, body)``. 4xx (other than 408/429) is returned, not retried."""
    hdrs = {"User-Agent": USER_AGENT, "Accept": "*/*"}
    hdrs.update(headers or {})
    last: Exception | None = None
    for attempt in range(HTTP_ATTEMPTS):
        if attempt:
            time.sleep(min(30.0, 1.5 * 2 ** (attempt - 1)))
        req = urllib.request.Request(url, headers=hdrs, method=method)
        try:
            with urllib.request.urlopen(req, timeout=HTTP_TIMEOUT_S) as resp:
                body = resp.read()
                Net.add(len(body))
                return resp.status, resp.headers, body
        except urllib.error.HTTPError as err:
            if err.code in (408, 429) or err.code >= 500:
                last = err
                continue
            return err.code, err.headers, b""
        except _TRANSIENT as err:
            last = err
            continue
    raise RuntimeError(f"giving up on {url} after {HTTP_ATTEMPTS} attempts: {last!r}")


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def write_atomic(path: Path, data: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(path.name + ".part")
    tmp.write_bytes(data)
    os.replace(tmp, path)


def note_download() -> None:
    """Remember on which local dates anything was downloaded into the cache."""
    path = CACHE / "retrieval.json"
    today = time.strftime("%Y-%m-%d")
    with Net.lock:
        dates = set(json.loads(path.read_text("utf-8"))["download_dates"]) if path.exists() else set()
        if today not in dates:
            dates.add(today)
            write_atomic(path, json.dumps({"download_dates": sorted(dates)}, indent=2).encode())


def check_retrieval_date() -> None:
    path = CACHE / "retrieval.json"
    dates = json.loads(path.read_text("utf-8"))["download_dates"] if path.exists() else []
    if dates != [RETRIEVED]:
        raise SystemExit(
            f"cache was downloaded on {dates}, but the script labels the pack as retrieved "
            f"{RETRIEVED}. Update RETRIEVED and PACK_VERSION in prepare_atlas.py (or delete "
            f"the cache and download everything on one day)."
        )


def fetch_whole_file(url: str, dest: Path, expect_sha256: str | None = None) -> dict:
    """Download ``url`` to ``dest`` unless cached; return ``{url, bytes, sha256}``."""
    if not dest.exists():
        status, _, body = http_request(url)
        if status != 200:
            raise RuntimeError(f"{url}: HTTP {status}")
        write_atomic(dest, body)
        note_download()
        log(f"  downloaded {dest.name} ({len(body):,} bytes)")
    digest = sha256_file(dest)
    if expect_sha256 and digest != expect_sha256:
        raise RuntimeError(f"{dest}: sha256 {digest} does not match the pinned {expect_sha256}")
    return {"url": url, "bytes": dest.stat().st_size, "sha256": digest}


# --------------------------------------------------------------------------------------
# Copernicus DEM: range reader + coarsest-overview fetch
# --------------------------------------------------------------------------------------


class RangeStore:
    """Block cache over HTTP range requests for one remote object."""

    def __init__(self, url: str):
        self.url = url
        self.size: int | None = None
        self.etag: str | None = None
        self.last_modified: str | None = None
        self.blocks: dict[int, bytes] = {}
        self.bytes_fetched = 0
        self.requests = 0
        self.error: Exception | None = None

    def open(self, path: str | None = None, mode: str = "rb") -> "RangeFile":
        return RangeFile(self)

    def _fetch(self, start: int, end: int) -> bytes:
        status, headers, body = http_request(self.url, {"Range": f"bytes={start}-{end - 1}"})
        if status != 206:
            raise RuntimeError(f"{self.url}: expected HTTP 206 for a range request, got {status}")
        match = re.fullmatch(r"bytes (\d+)-(\d+)/(\d+)", headers.get("Content-Range", ""))
        if not match or int(match.group(1)) != start:
            raise RuntimeError(f"{self.url}: unexpected Content-Range {headers.get('Content-Range')!r}")
        if len(body) != int(match.group(2)) - start + 1:
            raise RuntimeError(f"{self.url}: short range response")
        etag = (headers.get("ETag") or "").strip('"')
        if self.etag is not None and etag != self.etag:
            raise RuntimeError(f"{self.url}: ETag changed between range requests")
        self.etag = etag
        self.size = int(match.group(3))
        self.last_modified = headers.get("Last-Modified")
        self.bytes_fetched += len(body)
        self.requests += 1
        return body

    def ensure_size(self) -> int:
        if self.size is None:
            self.read_at(0, 1)
        assert self.size is not None
        return self.size

    def read_at(self, pos: int, n: int) -> bytes:
        if n <= 0:
            return b""
        end = pos + n if self.size is None else min(pos + n, self.size)
        if end <= pos:
            return b""
        b0, b1 = pos // RANGE_BLOCK, (end - 1) // RANGE_BLOCK
        missing = [i for i in range(b0, b1 + 1) if i not in self.blocks]
        if missing:
            lo, hi = missing[0], missing[-1]
            stop = (hi + 1) * RANGE_BLOCK
            if self.size is not None:
                stop = min(stop, self.size)
            data = self._fetch(lo * RANGE_BLOCK, stop)
            for i in range(lo, hi + 1):
                self.blocks[i] = data[(i - lo) * RANGE_BLOCK : (i - lo + 1) * RANGE_BLOCK]
        buf = b"".join(self.blocks[i] for i in range(b0, b1 + 1))
        return buf[pos - b0 * RANGE_BLOCK : end - b0 * RANGE_BLOCK]


class RangeFile:
    """Minimal read-only file object; ``fs``/``path``/``mode`` let rasterio clone it."""

    def __init__(self, store: RangeStore):
        self.fs = store
        self.path = store.url
        self.mode = "rb"
        self._pos = 0

    def tell(self) -> int:
        return self._pos

    def seek(self, offset: int, whence: int = 0) -> int:
        try:
            if whence == 0:
                self._pos = offset
            elif whence == 1:
                self._pos += offset
            else:
                self._pos = self.fs.ensure_size() + offset
        except Exception as err:  # surfaced by fetch_tile after GDAL reports failure
            self.fs.error = err
            raise
        return self._pos

    def read(self, n: int = -1) -> bytes:
        try:
            if n < 0:
                n = self.fs.ensure_size() - self._pos
            data = self.fs.read_at(self._pos, n)
        except Exception as err:
            self.fs.error = err
            return b""
        self._pos += len(data)
        return data

    def close(self) -> None:
        pass


def tile_name(lat: int, lon: int) -> str:
    return f"N{lat:02d}_00_E{lon:03d}_00"


def tile_url(name: str) -> str:
    stem = f"Copernicus_DSM_COG_30_{name}_DEM"
    return f"{DEM_BASE}{stem}/{stem}.tif"


def fetch_tile(name: str) -> None:
    """Read the coarsest internal overview of one COG and cache it as .npy + .json."""
    npy, meta_path = TILE_CACHE / f"{name}.npy", TILE_CACHE / f"{name}.json"
    if npy.exists() and meta_path.exists():
        return
    url = tile_url(name)
    last: Exception | None = None
    for attempt in range(4):
        if attempt:
            time.sleep(2.0 * attempt)
        store = RangeStore(url)
        fp = FilePath(store.open())
        try:
            with rasterio.Env(GDAL_DISABLE_READDIR_ON_OPEN="EMPTY_DIR"):
                with fp.open() as ds:
                    if ds.count != 1 or ds.dtypes[0] != "float32" or ds.crs.to_epsg() != 4326:
                        raise RuntimeError(f"{name}: unexpected raster layout")
                    base_shape = [ds.height, ds.width]
                    factors = ds.overviews(1)
                    nodata = ds.nodata
                if not factors:
                    raise RuntimeError(f"{name}: no internal overviews")
                level = len(factors) - 1
                with fp.open(overview_level=level) as ds:
                    arr = ds.read(1)
                    bounds = [ds.bounds.left, ds.bounds.bottom, ds.bounds.right, ds.bounds.top]
            if store.error is not None:
                raise store.error
            if arr.dtype != np.float32 or arr.shape != (
                base_shape[0] // factors[-1],
                base_shape[1] // factors[-1],
            ):
                raise RuntimeError(f"{name}: unexpected overview shape {arr.shape}")
            meta = {
                "tile": name,
                "url": url,
                "etag": store.etag,
                "content_length": store.size,
                "last_modified": store.last_modified,
                "bytes_fetched": store.bytes_fetched,
                "range_requests": store.requests,
                "base_shape": base_shape,
                "overview_level": level,
                "overview_factor": factors[-1],
                "overview_shape": list(arr.shape),
                "bounds": bounds,
                "source_nodata": nodata,
            }
            TILE_CACHE.mkdir(parents=True, exist_ok=True)
            tmp = npy.with_name(npy.name + ".part")
            with open(tmp, "wb") as fh:
                np.save(fh, arr)
            os.replace(tmp, npy)
            write_atomic(meta_path, json.dumps(meta, indent=2, sort_keys=True).encode())
            note_download()
            return
        except Exception as err:  # noqa: BLE001 - retried, then re-raised with context
            last = store.error or err
        finally:
            fp.close()
    raise RuntimeError(f"failed to read {url}: {last!r}")


def prepare_dem_cache() -> tuple[list[str], list[str], dict]:
    """Return (present tile names, missing tile names, tileList input record)."""
    tile_list = fetch_whole_file(DEM_TILE_LIST_URL, DEM_CACHE / "tileList.txt")
    listed = set(
        re.findall(
            r"Copernicus_DSM_COG_30_([NS]\d{2}_00_[EW]\d{3}_00)_DEM",
            (DEM_CACHE / "tileList.txt").read_text("ascii"),
        )
    )
    expected = [tile_name(lat, lon) for lat in range(SOUTH, NORTH) for lon in range(WEST, EAST)]
    present = sorted(n for n in expected if n in listed)
    missing = sorted(n for n in expected if n not in listed)

    # tileList.txt is the bucket's own inventory; confirm once that the tiles it omits
    # really do not exist, so that "missing" is a verified statement.
    check_path = DEM_CACHE / "missing_check.json"
    checked = json.loads(check_path.read_text("utf-8")) if check_path.exists() else {}
    todo = [n for n in missing if n not in checked]
    if todo:
        with concurrent.futures.ThreadPoolExecutor(WORKERS) as pool:
            for name, (status, _, _) in zip(
                todo, pool.map(lambda n: http_request(tile_url(n), method="HEAD"), todo)
            ):
                checked[name] = status
        write_atomic(check_path, json.dumps(checked, indent=2, sort_keys=True).encode())
        note_download()
    wrong = {n: checked[n] for n in missing if checked[n] not in (403, 404)}
    if wrong:
        raise RuntimeError(f"tiles absent from tileList.txt but not 403/404: {wrong}")

    todo = [n for n in present if not (TILE_CACHE / f"{n}.json").exists()]
    if todo:
        log(f"  fetching coarsest overview of {len(todo)} tiles with {WORKERS} workers ...")
        done = 0
        with concurrent.futures.ThreadPoolExecutor(WORKERS) as pool:
            for _ in pool.map(fetch_tile, todo):
                done += 1
                if done % 50 == 0 or done == len(todo):
                    log(f"    {done}/{len(todo)} tiles, {Net.bytes_received:,} bytes so far")
    return present, missing, tile_list


# --------------------------------------------------------------------------------------
# Relief: exact area-weighted mean on a regular grid (60 and 30 arc-second)
# --------------------------------------------------------------------------------------

# All tile and cell edges are whole multiples of a quarter arc-second, so overlap
# lengths are exact integers and the weighted mean can be done in integer arithmetic.
Q_PER_DEG = 3600 * 4
HEIGHT_FP = 1024  # heights are carried as 1/1024 m fixed point


class Grid:
    """A regular lat/lon grid, row 0 northernmost, on the quarter-arc-second lattice."""

    def __init__(self, west: float, north: float, cols: int, rows: int, cell_arcsec: int):
        self.west, self.north = west, north
        self.cols, self.rows, self.cell_arcsec = cols, rows, cell_arcsec
        self.cell_q = cell_arcsec * 4
        self.west_q, self.north_q = to_q(west), to_q(north)
        self.east, self.south = west + cols * cell_arcsec / 3600.0, north - rows * cell_arcsec / 3600.0

    def centres(self) -> tuple[np.ndarray, np.ndarray]:
        """(longitudes of the columns, latitudes of the rows), cell centres in degrees."""
        per_deg = 3600.0 / self.cell_arcsec
        return (
            self.west + (np.arange(self.cols) + 0.5) / per_deg,
            self.north - (np.arange(self.rows) + 0.5) / per_deg,
        )

    def cell_of(self, lat: float, lon: float) -> tuple[int, int]:
        """(row, col) of the cell containing a point; a point on a cell edge goes south / east."""
        per_deg = 3600.0 / self.cell_arcsec
        return (
            math.floor(round((self.north - lat) * per_deg, 9)),
            math.floor(round((lon - self.west) * per_deg, 9)),
        )


def to_q(deg: float) -> int:
    value = deg * Q_PER_DEG
    if abs(value - round(value)) > 1e-5:
        raise RuntimeError(f"edge {deg!r} is not on the quarter-arc-second lattice")
    return round(value)


REGION = Grid(WEST, NORTH, COLS, ROWS, CELL_ARCSEC)
UKRAINE = Grid(U_WEST, U_NORTH, U_COLS, U_ROWS, U_CELL_ARCSEC)


def overlap_matrix(
    tgt_start: int, tgt_count: int, cell_q: int, src_start: int, src_step: int, src_count: int
) -> np.ndarray:
    """Overlap length (quarter arc-seconds) of each target cell with each source pixel."""
    t_lo = tgt_start + cell_q * np.arange(tgt_count, dtype=np.int64)
    s_lo = src_start + src_step * np.arange(src_count, dtype=np.int64)
    lo = np.maximum(t_lo[:, None], s_lo[None, :])
    hi = np.minimum(t_lo[:, None] + cell_q, s_lo[None, :] + src_step)
    return np.clip(hi - lo, 0, None)


def build_relief(grid: Grid, present: list[str]) -> tuple[np.ndarray, np.ndarray]:
    """Return (int16 elevation, bool tile-valid mask) on ``grid``.

    Every cell is the exact area-weighted mean of the cached 12 arc-second source pixels
    that overlap it (never a nearest-neighbour sample).
    """
    cell_q, rows, cols = grid.cell_q, grid.rows, grid.cols
    num = np.zeros((rows, cols), dtype=np.int64)  # sum of weight * height_fp
    den = np.zeros((rows, cols), dtype=np.int64)  # sum of weight over finite pixels
    x0, s0 = grid.west_q, 0  # s = distance south of the north edge
    for name in present:
        meta = json.loads((TILE_CACHE / f"{name}.json").read_text("utf-8"))
        left, bottom, right, top = (to_q(v) for v in meta["bounds"])
        h, w = meta["overview_shape"]
        px, py = (right - left) // w, (top - bottom) // h
        if px * w != right - left or py * h != top - bottom:
            raise RuntimeError(f"{name}: overview pixels are not on the lattice")
        lat, lon = int(name[1:3]), int(name[8:11])
        # Pixel centres of the native grid sit on whole degrees, so the tile is shifted
        # by half a native pixel to the north-west of its nominal 1x1 degree cell.
        if not (0 < lon * Q_PER_DEG - left < px and 0 < top - (lat + 1) * Q_PER_DEG < py):
            raise RuntimeError(f"{name}: georeferencing does not match the tile name")

        c_lo = max(0, (left - x0) // cell_q)
        c_hi = min(cols, -((x0 - right) // cell_q))
        s_top = grid.north_q - top  # may be negative for the northernmost row of tiles
        r_lo = max(0, (s_top - s0) // cell_q)
        r_hi = min(rows, -((s0 - (s_top + py * h)) // cell_q))
        if c_hi <= c_lo or r_hi <= r_lo:
            continue  # the tile does not touch this grid
        arr = np.load(TILE_CACHE / f"{name}.npy")
        if arr.shape != (h, w):
            raise RuntimeError(f"{name}: cached array shape {arr.shape} does not match its metadata")
        wx = overlap_matrix(x0 + c_lo * cell_q, c_hi - c_lo, cell_q, left, px, w)
        wy = overlap_matrix(s0 + r_lo * cell_q, r_hi - r_lo, cell_q, s_top, py, h)

        finite = np.isfinite(arr)
        height_fp = np.rint(np.where(finite, arr, 0).astype(np.float64) * HEIGHT_FP).astype(np.int64)
        num[r_lo:r_hi, c_lo:c_hi] += wy @ height_fp @ wx.T
        den[r_lo:r_hi, c_lo:c_hi] += wy @ finite.astype(np.int64) @ wx.T

    full = cell_q * cell_q
    if den.max() > full:
        raise RuntimeError("tiles overlap: a cell received more than its own area")
    # A cell is valid when at least half of its area is covered by finite source pixels.
    # Tiles are shifted by 1.5 arc-seconds, so this is exactly "the tile that nominally
    # contains the cell exists"; slivers reaching into a missing tile's cell stay no-data.
    valid = den * 2 >= full
    safe = np.where(valid, den, 1) * HEIGHT_FP
    metres = np.floor_divide(2 * num + safe, 2 * safe)  # round half up, exact
    metres = np.clip(metres, -32767, 32767)
    elev = np.where(valid, metres, NODATA).astype("<i2")
    return elev, valid


# --------------------------------------------------------------------------------------
# Vector layers
# --------------------------------------------------------------------------------------

BBOX = box(WEST, SOUTH, EAST, NORTH)


def load_geojson(stem: str) -> list[dict]:
    with open(NE_CACHE / f"{stem}.geojson", encoding="utf-8") as fh:
        return json.load(fh)["features"]


def lower_props(feature: dict) -> dict:
    return {k.lower(): v for k, v in feature["properties"].items()}


def iter_parts(geom):
    if geom is None or geom.is_empty:
        return
    if hasattr(geom, "geoms"):
        for part in geom.geoms:
            yield from iter_parts(part)
    else:
        yield geom


def clip_to_bbox(feature: dict):
    """Source geometry clipped to the pack bounds (None if it does not reach them)."""
    if feature.get("geometry") is None:
        return None
    geom = shape(feature["geometry"])
    minx, miny, maxx, maxy = geom.bounds
    if maxx < WEST or minx > EAST or maxy < SOUTH or miny > NORTH:
        return None
    if not geom.is_valid:
        geom = shapely.make_valid(geom)
    clipped = shapely.intersection(geom, BBOX)
    return None if clipped.is_empty else clipped


def only(geom, kind: str):
    parts = [p for p in iter_parts(geom) if p.geom_type == kind]
    if not parts:
        return None
    return shapely.multipolygons(parts) if kind == "Polygon" else shapely.multilinestrings(parts)


def to_int_points(coords) -> list[list[int]]:
    """round(degrees * 10000) per coordinate, consecutive duplicates removed."""
    arr = np.rint(np.asarray(coords, dtype=np.float64)[:, :2] * COORD_SCALE).astype(np.int64)
    keep = np.ones(len(arr), dtype=bool)
    keep[1:] = np.any(arr[1:] != arr[:-1], axis=1)
    return arr[keep].tolist()


def ring_area2(points: list[list[int]]) -> int:
    """Twice the signed area (positive = counter-clockwise), exact."""
    total = 0
    for (x1, y1), (x2, y2) in zip(points, points[1:]):
        total += x1 * y2 - x2 * y1
    return total


def clean_ring(coords, want_ccw: bool):
    points = to_int_points(coords)
    if points and points[0] != points[-1]:
        points.append(points[0])
    if len(points) < 4:
        return None
    area2 = ring_area2(points)
    if area2 == 0:
        return None
    if (area2 > 0) != want_ccw:
        points.reverse()
    return points


def quantise_polygons(geom) -> list[list[list[list[int]]]]:
    """Integer rings (outer first, closed, outer CCW / holes CW), valid after rounding."""
    done: list[list[list[list[int]]]] = []
    pending = [p for p in iter_parts(geom) if p.geom_type == "Polygon"]
    for _ in range(5):
        retry = []
        for poly in pending:
            outer = clean_ring(poly.exterior.coords, True)
            if outer is None:
                continue
            holes = [r for r in (clean_ring(h.coords, False) for h in poly.interiors) if r]
            holes.sort()
            candidate = Polygon(outer, holes)
            if candidate.is_valid:
                done.append([outer] + holes)
            else:  # rounding made a ring touch or cross itself: repair and round again
                retry.extend(
                    p for p in iter_parts(shapely.make_valid(candidate)) if p.geom_type == "Polygon"
                )
        pending = retry
        if not pending:
            break
    if pending:
        raise RuntimeError("could not make a polygon valid after coordinate rounding")
    done.sort(key=lambda rings: (-abs(ring_area2(rings[0])), rings))
    return done


def quantise_lines(geom) -> list[list[list[int]]]:
    lines = []
    for part in iter_parts(geom):
        if part.geom_type == "LineString":
            points = to_int_points(part.coords)
            if len(points) >= 2:
                lines.append(points)
    return lines


def prop_string(value) -> str | None:
    """Stringify a source attribute; None for missing (null, empty, Natural Earth's -99)."""
    if value is None or isinstance(value, bool):
        return None
    if isinstance(value, float):
        if not math.isfinite(value):
            return None
        text = str(int(value)) if value == int(value) else repr(value)
    else:
        text = str(value).strip()
    return None if text in ("", "-99") else text


def pick_props(props: dict, keys: list[str]) -> dict:
    out = {}
    for key in keys:
        text = prop_string(props.get(key))
        if text is not None:
            out[key] = text
    return out


def finish_layer(layer_id: str, geometry: str, features: list[dict]) -> dict:
    """Make ids unique (suffix -2, -3 ... in a content-defined order) and sort by id."""
    features.sort(key=lambda f: (f["id"], json.dumps(f, sort_keys=True)))
    seen: dict[str, int] = {}
    for feature in features:
        base = feature["id"]
        seen[base] = seen.get(base, 0) + 1
        if seen[base] > 1:
            feature["id"] = f"{base}-{seen[base]}"
    ids = [f["id"] for f in features]
    if len(set(ids)) != len(ids):
        raise RuntimeError(f"{layer_id}: ids are not unique")
    features.sort(key=lambda f: f["id"])
    return {
        "schema_version": 1,
        "layer_id": layer_id,
        "geometry": geometry,
        "coord_scale": COORD_SCALE,
        "features": features,
    }


def build_countries(variant: str, stem: str) -> dict:
    features = []
    for src in load_geojson(stem):
        clipped = only(clip_to_bbox(src), "Polygon")
        if clipped is None:
            continue
        polygons = quantise_polygons(clipped.simplify(SIMPLIFY_TOLERANCE_DEG, preserve_topology=True))
        if not polygons:
            continue
        props = lower_props(src)
        features.append(
            {
                "id": str(props["adm0_a3"]),
                "name": str(props["name_long"]),
                "props": pick_props(props, ["iso_a3", "name", "sovereignt", "type", "pop_est", "continent"]),
                "polygons": polygons,
            }
        )
    return finish_layer(f"countries_{variant}", "polygon", features)


def river_id(props: dict) -> str:
    """Rivers carry no ne_id: use rivernum + feature class, e.g. ``116-river``.

    Natural Earth reuses a rivernum for several pieces; finish_layer then appends -2, -3 ...
    """
    num = prop_string(props.get("rivernum"))
    kind = re.sub(r"[^a-z0-9]+", "-", str(props.get("featurecla") or "").lower()).strip("-")
    return f"{num if num is not None else 'x'}-{kind or 'river'}"


def source_id(props: dict, geom) -> str:
    """Stable id from Natural Earth's ne_id; falls back to a hash of name and geometry."""
    ne_id = prop_string(props.get("ne_id"))
    if ne_id is not None:
        return ne_id
    digest = hashlib.sha256((str(props.get("name")) + "|" + geom.wkb_hex).encode()).hexdigest()
    return "x" + digest[:12]


def build_lakes() -> dict:
    features = []
    for src in load_geojson("ne_10m_lakes"):
        clipped = only(clip_to_bbox(src), "Polygon")
        if clipped is None:
            continue
        polygons = quantise_polygons(clipped.simplify(SIMPLIFY_TOLERANCE_DEG, preserve_topology=True))
        if not polygons:
            continue
        props = lower_props(src)
        features.append(
            {
                "id": source_id(props, shape(src["geometry"])),
                "name": prop_string(props.get("name")) or "",
                "props": pick_props(props, ["scalerank"]),
                "polygons": polygons,
            }
        )
    return finish_layer("lakes", "polygon", features)


def build_rivers() -> dict:
    features = []
    for src in load_geojson("ne_10m_rivers_lake_centerlines"):
        clipped = only(clip_to_bbox(src), "LineString")
        if clipped is None:
            continue
        lines = quantise_lines(clipped.simplify(SIMPLIFY_TOLERANCE_DEG, preserve_topology=True))
        if not lines:
            continue
        props = lower_props(src)
        features.append(
            {
                "id": river_id(props),
                "name": prop_string(props.get("name")) or "",
                "props": pick_props(props, ["scalerank"]),
                "lines": lines,
            }
        )
    return finish_layer("rivers", "line", features)


def build_places() -> dict:
    features = []
    for src in load_geojson("ne_10m_populated_places_simple"):
        if src.get("geometry") is None:
            continue
        lon, lat = src["geometry"]["coordinates"][:2]
        if not (WEST <= lon <= EAST and SOUTH <= lat <= NORTH):
            continue
        props = lower_props(src)
        out_props = pick_props(props, ["adm0name", "featurecla", "pop_max", "scalerank"])
        out_props["capital"] = "1" if "capital" in str(props.get("featurecla") or "").lower() else "0"
        features.append(
            {
                "id": source_id(props, Point(lon, lat)),
                "name": prop_string(props.get("name")) or "",
                "props": out_props,
                "point": [int(round(lon * COORD_SCALE)), int(round(lat * COORD_SCALE))],
            }
        )
    return finish_layer("places", "point", features)


# Natural Earth attributes Crimea and Sevastopol to Russia in its default admin-1 file (and
# files them under adm0 RUS); their ISO 3166-2:UA codes are UA-43 and UA-40. The `ukr`
# country layer shows both inside Ukraine, so the oblast layer follows that convention and
# includes them, recording the source's own attribution in `source_adm0_a3`.
CRIMEA_ISO = {"UA-43", "UA-40"}
OBLAST_NAMES = {"UA-32": "Kyiv Oblast", "UA-30": "Kyiv City", "UA-43": "Crimea"}
OBLAST_KINDS = {"UA-30": "city", "UA-40": "city", "UA-43": "autonomous republic"}
HIGHWAY_TYPES = ("Major Highway", "Secondary Highway")
ROAD_COUNTS: dict[str, int] = {}  # filled by build_roads, quoted in ATTRIBUTION.md


def ukraine_polygon():
    """The `ukr` Ukraine outline at full source detail (the convention of the pack)."""
    for src in load_geojson("ne_10m_admin_0_countries_ukr"):
        if lower_props(src)["adm0_a3"] == "UKR":
            return only(clip_to_bbox(src), "Polygon")
    raise RuntimeError("no UKR feature in ne_10m_admin_0_countries_ukr")


def build_oblasts() -> dict:
    """Ukrainian first-level divisions in the pack's `ukr` boundary convention."""
    sources = []
    for src in load_geojson("ne_10m_admin_1_states_provinces"):
        props = lower_props(src)
        if props.get("adm0_a3") == "UKR" or props.get("iso_3166_2") in CRIMEA_ISO:
            clipped = only(clip_to_bbox(src), "Polygon")
            if clipped is not None:
                sources.append((props, clipped))
    # Simplify all oblasts together as one coverage so that neighbouring oblasts keep
    # sharing their border exactly (a separate simplification would open slivers).
    simplified = shapely.coverage_simplify([g for _, g in sources], SIMPLIFY_TOLERANCE_DEG)
    features = []
    for (props, _), geom in zip(sources, simplified):
        polygons = quantise_polygons(geom)
        if not polygons:
            continue
        iso = str(props.get("iso_3166_2"))
        out = pick_props(props, ["iso_3166_2", "name_uk", "adm1_code"])
        out["kind"] = OBLAST_KINDS.get(iso, "oblast")
        out["source_adm0_a3"] = str(props.get("adm0_a3"))
        features.append(
            {
                "id": source_id(props, Point(0, 0)),
                "name": OBLAST_NAMES.get(iso) or prop_string(props.get("name_en")) or str(props["name"]),
                "props": out,
                "polygons": polygons,
            }
        )
    return finish_layer("oblasts_ukr", "polygon", features)


def build_roads(ukraine) -> dict:
    """Natural Earth major and secondary highways inside Ukraine (coarse, incomplete)."""
    features = []
    for src in load_geojson("ne_10m_roads"):
        props = lower_props(src)
        if props.get("type") not in HIGHWAY_TYPES or src.get("geometry") is None:
            continue
        geom = shape(src["geometry"])
        if not geom.intersects(ukraine):
            continue
        clipped = only(shapely.intersection(geom, ukraine), "LineString")
        if clipped is None:
            continue
        lines = quantise_lines(clipped.simplify(SIMPLIFY_TOLERANCE_DEG, preserve_topology=True))
        if not lines:
            continue
        ROAD_COUNTS[props["type"]] = ROAD_COUNTS.get(props["type"], 0) + 1
        features.append(
            {
                "id": source_id(props, geom),
                "name": prop_string(props.get("name")) or "",
                "props": pick_props(props, ["type", "scalerank", "expressway"]),
                "lines": lines,
            }
        )
    return finish_layer("roads_ukr", "line", features)


def layer_bytes(layer: dict) -> bytes:
    text = json.dumps(layer, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    return (text + "\n").encode("utf-8")


def build_land_mask(grid: Grid) -> np.ndarray:
    """True where the cell centre is inside (or on the edge of) any de facto country polygon."""
    lon, lat = grid.centres()
    land = np.zeros((grid.rows, grid.cols), dtype=bool)
    for src in load_geojson("ne_10m_admin_0_countries"):
        geom = only(clip_to_bbox(src), "Polygon")  # full source detail, not simplified
        if geom is None:
            continue
        minx, miny, maxx, maxy = geom.bounds
        c0, c1 = np.searchsorted(lon, minx, "left"), np.searchsorted(lon, maxx, "right")
        r0, r1 = np.searchsorted(-lat, -maxy, "left"), np.searchsorted(-lat, -miny, "right")
        if c0 >= c1 or r0 >= r1:
            continue
        xx, yy = np.meshgrid(lon[c0:c1], lat[r0:r1])
        shapely.prepare(geom)
        land[r0:r1, c0:c1] |= shapely.intersects_xy(geom, xx, yy)
    return land


# --------------------------------------------------------------------------------------
# Checks
# --------------------------------------------------------------------------------------


def cell_of(lat: float, lon: float) -> tuple[int, int]:
    """(row, col) of the cell containing a point; a point on a cell edge goes south / east."""
    return math.floor(round((NORTH - lat) * 60, 9)), math.floor(round((lon - WEST) * 60, 9))


def check_relief(elev: np.ndarray, mask: np.ndarray) -> None:
    log("Relief sanity checks")
    assert elev.shape == (ROWS, COLS) == (840, 1920) and mask.shape == elev.shape
    assert elev.dtype == np.dtype("<i2") and mask.dtype == np.uint8
    log(f"  grid shape: {COLS} cols x {ROWS} rows, int16 LE, row 0 = north")

    kyiv = int(elev[cell_of(50.45, 30.52)])
    log(f"  Kyiv (50.45N, 30.52E): {kyiv} m (expected 80..220)")
    assert 80 <= kyiv <= 220

    r0, _ = cell_of(49.5, 22.0)
    r1, _ = cell_of(47.5, 22.0)
    c0, c1 = cell_of(49.5, 22.0)[1], cell_of(49.5, 26.0)[1]
    window = elev[r0:r1, c0:c1]
    rr, cc = np.unravel_index(int(np.argmax(window)), window.shape)
    peak = int(window[rr, cc])
    peak_lat = NORTH - (r0 + rr + 0.5) / 60
    peak_lon = WEST + (c0 + cc + 0.5) / 60
    log(f"  Carpathian maximum in 47.5-49.5N, 22-26E: {peak} m at {peak_lat:.3f}N, {peak_lon:.3f}E (expected > 1500)")
    assert peak > 1500

    sea = cell_of(43.5, 34.0)
    log(f"  open Black Sea (43.5N, 34.0E): value {int(elev[sea])}, mask {int(mask[sea])} (expected -32768, bit 0 clear)")
    assert elev[sea] == NODATA and not mask[sea] & MASK_TILE

    share = float(np.count_nonzero(mask & MASK_TILE)) / mask.size
    log(f"  share of cells with bit 0 (tile present): {share:.6f} (expected 0.80..0.99)")
    assert 0.80 <= share <= 0.99

    assert np.array_equal(elev == NODATA, (mask & MASK_TILE) == 0), "no-data and bit 0 disagree"
    values = elev[elev != NODATA]
    counts = [int(np.count_nonzero(mask == v)) for v in range(4)]
    log(f"  valid elevation range: {int(values.min())} .. {int(values.max())} m; mask value counts 0..3: {counts}")
    assert int(mask.max()) <= 3


def check_relief_detail(elev: np.ndarray, mask: np.ndarray, coarse: np.ndarray) -> None:
    """Checks of the 30 arc-second Ukraine relief, including its agreement with the 60 arc-second one."""
    log("Ukraine detail relief sanity checks")
    g = UKRAINE
    assert elev.shape == (U_ROWS, U_COLS) == (1032, 2220) and mask.shape == elev.shape
    assert elev.dtype == np.dtype("<i2") and mask.dtype == np.uint8
    log(f"  grid shape: {U_COLS} cols x {U_ROWS} rows, {g.west}-{g.east} E, {g.south}-{g.north} N, 30 arc-second cells")

    kyiv = int(elev[g.cell_of(50.45, 30.52)])
    log(f"  Kyiv (50.45N, 30.52E): {kyiv} m (expected 80..220)")
    assert 80 <= kyiv <= 220

    def peak(lat0, lat1, lon0, lon1):
        r0, c0 = g.cell_of(lat1, lon0)
        r1, c1 = g.cell_of(lat0, lon1)
        window = elev[r0:r1, c0:c1]
        rr, cc = np.unravel_index(int(np.argmax(window)), window.shape)
        lat, lon = g.north - (r0 + rr + 0.5) / 120, g.west + (c0 + cc + 0.5) / 120
        return int(window[rr, cc]), lat, lon

    carp = peak(47.5, 49.5, 22.0, 26.0)
    log(f"  Carpathian maximum in 47.5-49.5N, 22-26E: {carp[0]} m at {carp[1]:.3f}N, {carp[2]:.3f}E (expected > 1700; Hoverla is 2061 m)")
    assert carp[0] > 1700
    crimea = peak(44.3, 45.2, 33.4, 35.0)
    log(f"  Crimean mountains maximum in 44.3-45.2N, 33.4-35E: {crimea[0]} m at {crimea[1]:.3f}N, {crimea[2]:.3f}E (expected 900..1600; Roman-Kosh is 1545 m)")
    assert 900 <= crimea[0] <= 1600
    assert np.array_equal(elev == NODATA, (mask & MASK_TILE) == 0), "no-data and bit 0 disagree"
    share = float(np.count_nonzero(mask & MASK_TILE)) / mask.size
    log(f"  share of cells with bit 0 (tile present): {share:.6f} (expected 0.80..0.999)")
    assert 0.80 <= share <= 0.999

    # Both grids average the same source pixels with exact area weights, and every 60 arc-second
    # cell is exactly four 30 arc-second cells: the mean of the four must match the coarse cell
    # to within the rounding of the two stored values.
    r0 = round((NORTH - U_NORTH) * 60)
    c0 = round((U_WEST - WEST) * 60)
    sub = coarse[r0 : r0 + U_ROWS // 2, c0 : c0 + U_COLS // 2].astype(np.int64)
    quad = elev.astype(np.int64).reshape(U_ROWS // 2, 2, U_COLS // 2, 2)
    ok = (quad != NODATA).all(axis=(1, 3)) & (sub != NODATA)
    mean4 = quad.sum(axis=(1, 3)) / 4.0
    worst = float(np.abs(mean4 - sub)[ok].max())
    log(f"  mean of four 30 arc-second cells against the 60 arc-second cell: {int(ok.sum()):,} cells, largest difference {worst:.2f} m (expected <= 1)")
    assert worst <= 1.0
    # The two grids must also agree on which cells have data.
    both = (quad != NODATA).all(axis=(1, 3))
    assert np.array_equal(both, sub != NODATA) or float(np.mean(both != (sub != NODATA))) < 0.01


PIP_TESTS = [
    # name, lat, lon, {variant: expected id}
    ("Simferopol", 44.95, 34.10, {"ukr": "UKR", "pol": "UKR", "defacto": "RUS"}),
    ("Kyiv", 50.45, 30.52, {"ukr": "UKR", "pol": "UKR", "defacto": "UKR"}),
    ("Warsaw", 52.23, 21.01, {"ukr": "POL", "pol": "POL", "defacto": "POL"}),
    ("Chisinau", 47.01, 28.86, {"ukr": "MDA", "pol": "MDA", "defacto": "MDA"}),
    ("Minsk", 53.90, 27.56, {"ukr": "BLR", "pol": "BLR", "defacto": "BLR"}),
]


def check_countries() -> None:
    """Point-in-polygon tests against the files as written (integer coordinates)."""
    log("Point-in-polygon checks on the written country layers")
    layers = {v: json.loads((STAGE / f"countries_{v}.json").read_text("utf-8")) for v, _ in COUNTRY_VARIANTS}
    for name, lat, lon, expected in PIP_TESTS:
        point = Point(round(lon * COORD_SCALE), round(lat * COORD_SCALE))
        results = []
        for variant, _ in COUNTRY_VARIANTS:
            hits = sorted(
                f["id"]
                for f in layers[variant]["features"]
                if any(Polygon(p[0], p[1:]).covers(point) for p in f["polygons"])
            )
            results.append(f"{variant}={','.join(hits) or 'none'}")
            assert hits == [expected[variant]], (name, variant, hits)
        log(f"  {name} ({lat:.2f}N, {lon:.2f}E): {'  '.join(results)}  OK")


OBLAST_PIP_TESTS = [
    # name, lat, lon, expected ISO 3166-2 code of the oblast
    ("Simferopol", 44.95, 34.10, "UA-43"),
    ("Sevastopol", 44.60, 33.52, "UA-40"),
    ("Kyiv", 50.45, 30.52, "UA-30"),
    ("Lviv", 49.84, 24.03, "UA-46"),
    ("Kharkiv", 49.99, 36.23, "UA-63"),
    ("Odesa", 46.48, 30.73, "UA-51"),
    ("Uzhhorod", 48.62, 22.29, "UA-21"),
    ("Dnipro", 48.46, 35.05, "UA-12"),
]
REQUIRED_PLACES = [  # oblast centres and the capital that the pack must carry
    "Kyiv", "Kharkiv", "Dnipro", "Odessa", "Donetsk", "Lviv", "Zaporizhzhya", "Mykolayiv", "Luhansk",
    "Khmelnytskyy", "Sevastopol", "Simferopol", "Vinnytsya", "Kherson", "Poltava", "Chernihiv",
    "Chernivtsi", "Cherkasy", "Sumy", "Zhytomyr", "Rivne", "Kirovohrad", "Ternopil", "Ivano-Frankivsk",
    "Lutsk", "Uzhgorod",
]


def check_oblasts() -> None:
    """Point-in-polygon on the written oblast layer, and its agreement with the Ukraine outline."""
    log("Oblast checks on the written layer")
    oblasts = json.loads((STAGE / "oblasts_ukr.json").read_text("utf-8"))["features"]
    assert len(oblasts) == 27, len(oblasts)  # 24 oblasts, Crimea, Kyiv City, Sevastopol
    shapes = {f["id"]: shapely.multipolygons([Polygon(p[0], p[1:]) for p in f["polygons"]]) for f in oblasts}
    by_iso = {f["props"]["iso_3166_2"]: f["id"] for f in oblasts}
    assert len(by_iso) == 27
    for name, lat, lon, iso in OBLAST_PIP_TESTS:
        point = Point(round(lon * COORD_SCALE), round(lat * COORD_SCALE))
        hits = sorted(
            f["props"]["iso_3166_2"] for f in oblasts if shapes[f["id"]].covers(point)
        )
        assert hits == [iso], (name, hits, iso)
        log(f"  {name} ({lat:.2f}N, {lon:.2f}E): {iso} {next(f['name'] for f in oblasts if f['props']['iso_3166_2'] == iso)}  OK")
    ukr_layer = json.loads((STAGE / "countries_ukr.json").read_text("utf-8"))["features"]
    outline = shapely.multipolygons(
        [Polygon(p[0], p[1:]) for f in ukr_layer if f["id"] == "UKR" for p in f["polygons"]]
    )
    union = shapely.union_all(list(shapes.values()))
    deg2 = COORD_SCALE * COORD_SCALE
    only_outline = shapely.difference(outline, union).area / deg2
    only_oblasts = shapely.difference(union, outline).area / deg2
    log(f"  Ukraine outline area not covered by oblasts: {only_outline:.4f} deg2; oblast area outside the outline: {only_oblasts:.4f} deg2 (of {outline.area / deg2:.2f})")
    assert only_outline < 0.05 and only_oblasts < 0.05


def check_ukrainian_places() -> None:
    """Every oblast centre is in places.json, and every Ukrainian place over 100 000 people."""
    log("Ukrainian places")
    places = json.loads((STAGE / "places.json").read_text("utf-8"))["features"]
    names = {f["name"] for f in places}
    missing = [n for n in REQUIRED_PLACES if n not in names]
    assert not missing, missing
    ukraine = shapely.multipolygons(
        [Polygon(p[0], p[1:]) for f in json.loads((STAGE / "countries_ukr.json").read_text("utf-8"))["features"]
         if f["id"] == "UKR" for p in f["polygons"]]
    )
    pts = shapely.points([f["point"] for f in places])
    inside = shapely.covers(ukraine, pts)
    big = [f for f, i in zip(places, inside) if i and int(f["props"].get("pop_max", "0")) > 100000]
    log(f"  {int(inside.sum())} places inside the ukr outline, {len(big)} of them above 100 000; all {len(REQUIRED_PLACES)} oblast centres present")
    # The source holds 55 places inside the outline (at Natural Earth 5.1.2).
    assert int(inside.sum()) >= 50 and len(big) >= 40


def check_places() -> None:
    """Report places whose Natural Earth country code disagrees with the polygon they fall in.

    places.json has one ``adm0name`` per place, taken from Natural Earth's de facto
    attribution. It does not follow the boundary variant, so this lists what a reader of
    the pack has to know (Crimean towns in the ``ukr`` and ``pol`` variants).
    """
    log("Places: Natural Earth adm0 attribution against each country layer")
    source = {}
    for src in load_geojson("ne_10m_populated_places_simple"):
        props = lower_props(src)
        source[prop_string(props.get("ne_id"))] = (props.get("adm0_a3"), props.get("adm0name"))
    places = json.loads((STAGE / "places.json").read_text("utf-8"))["features"]
    points = shapely.points([f["point"] for f in places])
    for variant, _ in COUNTRY_VARIANTS:
        layer = json.loads((STAGE / f"countries_{variant}.json").read_text("utf-8"))
        owner = [None] * len(places)
        for f in layer["features"]:
            geom = shapely.multipolygons([Polygon(p[0], p[1:]) for p in f["polygons"]])
            for i in np.flatnonzero(shapely.covers(geom, points)):
                owner[i] = f["id"]
        differs = sorted(
            f"{f['name']} ({source[f['id']][0]} in {o})"
            for f, o in zip(places, owner)
            if o is not None and source[f["id"]][0] != o
        )
        outside = sum(o is None for o in owner)
        log(f"  {variant}: {len(differs)} differ, {outside} of {len(places)} outside every simplified polygon")
        if differs:
            log(f"    {'; '.join(differs)}")


def check_layer_format(layer: dict) -> None:
    kind = layer["geometry"]
    ids = [f["id"] for f in layer["features"]]
    assert ids == sorted(ids) and len(set(ids)) == len(ids)
    lo, hi = (WEST * COORD_SCALE, SOUTH * COORD_SCALE), (EAST * COORD_SCALE, NORTH * COORD_SCALE)

    def inside(pt) -> bool:
        return isinstance(pt[0], int) and isinstance(pt[1], int) and lo[0] <= pt[0] <= hi[0] and lo[1] <= pt[1] <= hi[1]

    for f in layer["features"]:
        assert all(isinstance(k, str) and isinstance(v, str) for k, v in f["props"].items())
        if kind == "polygon":
            assert f["polygons"]
            for rings in f["polygons"]:
                for i, ring in enumerate(rings):
                    assert len(ring) >= 4 and ring[0] == ring[-1] and all(inside(p) for p in ring)
                    assert (ring_area2(ring) > 0) == (i == 0)
        elif kind == "line":
            assert f["lines"] and all(len(line) >= 2 and all(inside(p) for p in line) for line in f["lines"])
        else:
            assert inside(f["point"])


# --------------------------------------------------------------------------------------
# Attribution text and manifest
# --------------------------------------------------------------------------------------


def attribution_md(present: int, missing: int) -> str:
    return f"""# Attribution: atlas pack `{PACK_ID}` (version {PACK_VERSION})

Regional reference atlas for 13°E–45°E, 43°N–57°N: Ukraine, Poland, Slovakia, Hungary,
Romania, Moldova, Belarus, western Russia and the areas between them. The pack is
Ukraine-first: Ukraine has its own finer relief (30 arc-second, section 2), its oblasts and a
coarse highway layer; the neighbouring countries only give context. Every source file was
retrieved on {RETRIEVED} and processed with `tools/atlas-prep/prepare_atlas.py`. The pack is a
derived, generalised product for geographic reference only. It is not an authority on
international boundaries and must not be used for navigation or engineering.

## 1. Natural Earth: country outlines, lakes, rivers, populated places

- Dataset: Natural Earth 1:10m cultural and physical vectors
- Version: {NE_VERSION}, released {NE_DATE} (git tag `v{NE_VERSION}`, commit `{NE_COMMIT}`)
- Source: <https://github.com/nvkelso/natural-earth-vector/tree/v{NE_VERSION}> (files under
  `geojson/`); project site <https://www.naturalearthdata.com/>
- Licence: Public domain. Natural Earth states: "All versions of Natural Earth raster + vector
  map data found on this website are in the public domain."
- Credit: Made with Natural Earth. Free vector and raster map data @ naturalearthdata.com.

| Pack file | Natural Earth file |
| --- | --- |
| `countries_ukr.json` | `ne_10m_admin_0_countries_ukr.geojson` |
| `countries_pol.json` | `ne_10m_admin_0_countries_pol.geojson` |
| `countries_defacto.json` | `ne_10m_admin_0_countries.geojson` |
| `lakes.json` | `ne_10m_lakes.geojson` |
| `rivers.json` | `ne_10m_rivers_lake_centerlines.geojson` |
| `places.json` | `ne_10m_populated_places_simple.geojson` |
| `oblasts_ukr.json` | `ne_10m_admin_1_states_provinces.geojson` (Ukrainian features, see "Oblasts") |
| `roads_ukr.json` | `ne_10m_roads.geojson` (type "Major Highway" or "Secondary Highway", inside Ukraine) |

Changes made to the source data: clipped to the pack bounds, lines and polygon outlines
simplified with a tolerance of {SIMPLIFY_TOLERANCE_DEG}° (about 400 m), coordinates rounded to 0.0001°, attributes
reduced to the few listed in `tools/atlas-prep/README.md`. Each country was simplified on its
own, so neighbouring outlines can differ from each other by up to that tolerance.

### Boundary convention

The pack carries three country layers. The application shows `ukr` by default.

- `ukr` (default): {VARIANT_TEXT["ukr"]}
- `pol`: {VARIANT_TEXT["pol"]}
- `defacto`: {VARIANT_TEXT["defacto"]}

{SOURCE_POLICY}
In Natural Earth's own words, it "draws boundaries of sovereign states according to de facto
(“in fact”) status rather than de jure (“by law”)"; the point-of-view layers were added in
version 5 for users who need a different convention. The boundaries reflect the Natural Earth
data of May 2022 and have not been updated since. The same holds for water: the Kakhovka
Reservoir on the Dnipro, which drained after the dam was destroyed in June 2023, is still drawn.

### Oblasts

`oblasts_ukr.json` has the 27 first-level divisions of Ukraine: 24 oblasts, the Autonomous
Republic of Crimea, Kyiv City and Sevastopol. It follows the `ukr` convention of the country
layer, i.e. Crimea and Sevastopol are part of Ukraine. What the source itself shows: in
`ne_10m_admin_1_states_provinces.geojson` (default, de facto layer) Natural Earth attributes
the two features "Crimea" (ISO 3166-2 `UA-43`) and "Sevastopol" (`UA-40`) to Russia
(`ADM0_A3` = `RUS`); the other 25 Ukrainian features carry `UKR`. The pack keeps the source
attribution in the property `source_adm0_a3` of each oblast and takes the two Crimean features
into the oblast layer only because the `ukr` country layer shows Crimea inside Ukraine. This is
the source's depiction, not a statement by the pack. Kyiv City (`UA-30`) is a hole in the Kyiv
Oblast polygon (`UA-32`). The oblasts were simplified together as one coverage
(`shapely.coverage_simplify`, tolerance {SIMPLIFY_TOLERANCE_DEG}°), so neighbouring oblasts
share their borders exactly; their outer outline can differ from the `ukr` country outline by
the simplification tolerance. Names are Natural Earth's English names (`name_en`, with
"Kyiv Oblast" and "Kyiv City" to tell the two Kyivs apart); `name_uk` is the Ukrainian name.

### Highways

`roads_ukr.json` holds the Natural Earth road segments of type "Major Highway" ({ROAD_COUNTS["Major Highway"]} pieces) or
"Secondary Highway" ({ROAD_COUNTS["Secondary Highway"]} pieces) that lie inside the `ukr` Ukraine outline, clipped to it and
simplified. Natural Earth's 1:10m roads are a coarse, incomplete overview of trunk roads. They
are not a road map, are not routable and must not be used for navigation. Railways are not
included: Natural Earth's are too coarse for Ukraine.

### Places

`places.json` is a single layer shared by all three variants. Its `adm0name` attribute is
Natural Earth's de facto attribution and does not change with the variant: towns in Crimea
carry `adm0name` "Russia" even when the `ukr` or `pol` outlines are shown. To label a place
with the country of the displayed variant, test the point against that variant's polygons.

## 2. Copernicus DEM GLO-90: elevation overview for shaded relief

- Product: Copernicus DEM GLO-90 (COP-DEM_GLO-90-DGED), called "Copernicus WorldDEM™-90" in
  its licence. It is a **digital surface model**: heights include vegetation, buildings and
  other structures, not bare ground. Water bodies were flattened by the producer.
- Native sampling: 3 arc-seconds (about 90 m). Heights are metres above the EGM2008 geoid;
  horizontal datum WGS84.
- Release: 2021 release, as republished in Cloud Optimized GeoTIFF form in the AWS Open Data
  bucket `copernicus-dem-90m` (objects dated 2022-05-09),
  <https://registry.opendata.aws/copernicus-dem/>
- Acquisition: TanDEM-X mission, 2011–2015 (the producer filled gaps from older elevation models).
- DOI: <https://doi.org/{DEM_DOI}>
- Licence: "Licence for the use of the Copernicus WorldDEM™-90" (COP-DEM-GLO-90-F, Global 90m
  Full, Free & Open), <{DEM_LICENCE_URL}>.
  It grants reproduction, distribution, communication to the public, and adaptation,
  modification and combination with other data, free of charge, subject to the notices below.

Notice required by Article 6(b) of that licence for adapted or modified data, quoted exactly:

> {DEM_CREDIT}

Sentence required by Article 6(c), quoted exactly:

> {DEM_NOTICE}

Under Article 6(e), anyone who redistributes this pack or its relief files must keep both
notices and pass on the same obligations. Under Article 6(d), nothing here is endorsed by the
data provider, the licensor or any entity in charge of the Copernicus programme. Copernicus is a
trade mark owned by the European Union; WorldDEM™ is a trade mark owned by Airbus Defence and
Space GmbH.

### What the relief file is

`relief_60s.i16le.bin` is a **resampled 60 arc-second overview** of the 3 arc-second product,
not the product itself. One cell is about 1.9 km north–south and about 1.2 km east–west at
50°N: 20 times coarser than the source in latitude and 13 to 20 times in longitude. It is meant
for shaded relief at regional scale. Do not read spot heights, slopes or lines of sight from it.

How it was made: for each of the {present} one-degree source tiles that exist in the pack bounds,
the coarsest overview stored inside the tile's GeoTIFF was read (12″ × 12″ pixels south of
50°N, 18″ × 12″ from 50°N northwards; the bucket maintainer built these by averaging). Those
pixels were averaged onto the 60″ grid with exact area weights and rounded to whole metres.
The grid has {COLS} × {ROWS} cells, row 0 northernmost, int16 little-endian, no-data value {NODATA}.

The source has no tiles over open sea: {missing} of the {present + missing} one-degree cells in the pack bounds
are absent and are stored as no-data, never as zero. The source defines no no-data value of its
own, so sea and lake surfaces that fall inside an existing tile keep the producer's
water-surface height (about 0 m for the Black Sea, the Sea of Azov and the Baltic).

### The Ukraine detail relief

`relief_ukraine_30s.i16le.bin` is a second **resampled overview**, at **30 arc-seconds**
(about 0.93 km north–south and 0.6 km east–west at 50°N), over a Ukraine bounding box of
{U_WEST}°E–{U_EAST}°E, {U_SOUTH}°N–{U_NORTH}°N ({U_COLS} × {U_ROWS} cells, row 0 northernmost, int16
little-endian, no-data value {NODATA}). Ukraine itself spans about 22.1°E–40.2°E and
44.4°N–52.4°N; the box adds a margin. It is built exactly like the 60″ grid, from the same
cached 12″ overview pixels of the tiles, by exact area-weighted averaging (never by nearest
sampling), and is 2 × 2 finer: each 60″ cell is the mean of four detail cells to within the
rounding of the stored whole metres. Its mask `relief_ukraine_30s_mask.u8.bin` has the same two
bits as below. It is still an overview of a 90 m surface model: do not read spot heights,
slopes or lines of sight from it. The 60″ relief remains the context layer for the whole region.

### How the mask was built

`relief_mask.u8.bin` has one byte per relief cell, in the same layout.

- Bit 0 (value 1): a source tile is present and the averaged elevation is finite. In practice:
  at least half of the cell's area is covered by finite source pixels. The bit is clear exactly
  where the relief holds {NODATA}.
- Bit 1 (value 2): the centre of the cell lies inside the union of all country polygons of
  `ne_10m_admin_0_countries.geojson` at full source detail. The boundary variants move land
  between countries but not the coastline: the `ukr` file covers exactly the same area, the
  `pol` file differs by about 1 km² on the Croatia–Slovenia border. Natural Earth's 1:10m
  coastline is generalised, so this land flag and the DEM's own shoreline can disagree by a
  cell or two along coasts.

For the detail relief the land flag is the cell centre of the 30″ cell against the same polygons.

A cell with bit 0 set and bit 1 clear is water inside a source tile; a cell with bit 1 set and
bit 0 clear is Natural Earth land with no elevation data.
"""


def build_manifest(layers, present, missing, inputs, assets) -> dict:
    content = "".join(f"{a['sha256']}  {a['path']}\n" for a in assets)
    return {
        "schema_version": 1,
        "pack_type": "atlas",
        "pack_id": PACK_ID,
        "pack_version": PACK_VERSION,
        "title": TITLE,
        "retrieved": RETRIEVED,
        "projection": {
            "kind": "equirectangular",
            "standard_parallel_deg": 50,
            "central_meridian_deg": 29,
            "datum": "WGS84",
        },
        "bounds": {"west_deg": WEST, "east_deg": EAST, "south_deg": SOUTH, "north_deg": NORTH},
        "boundary_convention": {
            "default_variant": "ukr",
            "variants": {v: VARIANT_TEXT[v] for v, _ in COUNTRY_VARIANTS},
            "source_policy": SOURCE_POLICY,
        },
        "relief": {
            "asset": "relief_60s.i16le.bin",
            "mask_asset": "relief_mask.u8.bin",
            "cols": COLS,
            "rows": ROWS,
            "cell_arcsec": CELL_ARCSEC,
            "row_order": "north_to_south",
            "sample_type": "int16_le",
            "unit": "m",
            "nodata": NODATA,
            "mask_bits": {
                "1": "source tile present and elevation finite",
                "2": "cell centre inside Natural Earth land",
            },
            "product": "Copernicus DEM GLO-90",
            "kind": "digital surface model (includes vegetation and structures)",
            "native_sampling": "3 arc-seconds (about 90 m)",
            "release": "2021 release (AWS Open Data copy, objects dated 2022-05-09)",
            "acquisition": "TanDEM-X, 2011-2015",
            "label": (
                "Copernicus DEM GLO-90 (native 3″ ≈ 90 m), 2021 release, resampled to 60″ "
                f"(~1.9 km) overview; retrieved {RETRIEVED}"
            ),
            "tiles_expected": len(present) + len(missing),
            "tiles_present": len(present),
            "tiles_missing": missing,
        },
        "relief_detail": {
            "asset": "relief_ukraine_30s.i16le.bin",
            "mask_asset": "relief_ukraine_30s_mask.u8.bin",
            "cols": U_COLS,
            "rows": U_ROWS,
            "cell_arcsec": U_CELL_ARCSEC,
            "bounds": {"west_deg": U_WEST, "east_deg": U_EAST, "south_deg": U_SOUTH, "north_deg": U_NORTH},
            "row_order": "north_to_south",
            "sample_type": "int16_le",
            "unit": "m",
            "nodata": NODATA,
            "mask_bits": {
                "1": "source tile present and elevation finite",
                "2": "cell centre inside Natural Earth land",
            },
            "product": "Copernicus DEM GLO-90",
            "kind": "digital surface model (includes vegetation and structures)",
            "native_sampling": "3 arc-seconds (about 90 m)",
            "release": "2021 release (AWS Open Data copy, objects dated 2022-05-09)",
            "acquisition": "TanDEM-X, 2011-2015",
            "resampling": "exact area-weighted mean of the 12 arc-second overview pixels",
            "label": (
                "Copernicus DEM GLO-90 (native 3″ ≈ 90 m), 2021 release, resampled to 30″ "
                "(~0.9 km) overview; Ukraine detail"
            ),
        },
        "layers": layers,
        "sources": [
            {
                "id": "natural-earth",
                "title": "Natural Earth 1:10m cultural and physical vectors",
                "version": NE_VERSION,
                "date": NE_DATE,
                "url": f"https://github.com/nvkelso/natural-earth-vector/tree/v{NE_VERSION}",
                "licence": "Public domain",
                "credit": "Made with Natural Earth. Free vector and raster map data @ naturalearthdata.com.",
            },
            {
                "id": "copernicus-dem-glo90",
                "title": "Copernicus DEM GLO-90 (COP-DEM_GLO-90-DGED), Cloud Optimized GeoTIFF copy on AWS Open Data",
                "version": "2021 release",
                "date": "2022-05-09",
                "url": "https://registry.opendata.aws/copernicus-dem/",
                "licence_url": DEM_LICENCE_URL,
                "doi": DEM_DOI,
                "licence": (
                    "Licence for the use of the Copernicus WorldDEM™-90 (COP-DEM-GLO-90-F, Global 90m "
                    "Full, Free & Open): free of charge; reproduction, distribution, communication to "
                    "the public and adaptation permitted, subject to the notices in Article 6"
                ),
                "credit": DEM_CREDIT,
                "notice": DEM_NOTICE,
            },
        ],
        "inputs": inputs,
        "assets": assets,
        "content_hash": hashlib.sha256(content.encode("utf-8")).hexdigest(),
    }


# --------------------------------------------------------------------------------------
# QA preview (written to the cache, not part of the pack)
# --------------------------------------------------------------------------------------

FONT_5X7 = {
    "A": "0E11111F111111", "B": "1E11111E11111E", "C": "0E11101010110E", "D": "1E11111111111E",
    "E": "1F10101E10101F", "F": "1F10101E101010", "G": "0E11101711110F", "H": "1111111F111111",
    "I": "0E04040404040E", "J": "0702020202120C", "K": "11121418141211", "L": "1010101010101F",
    "M": "111B1515111111", "N": "11191513111111", "O": "0E11111111110E", "P": "1E11111E101010",
    "Q": "0E11111115120D", "R": "1E11111E141211", "S": "0F10100E01011E", "T": "1F040404040404",
    "U": "1111111111110E", "V": "11111111110A04", "W": "11111115151B11",
    "X": "11110A040A1111", "Y": "11110A04040404", "Z": "1F01020408101F", "-": "0000001F000000",
    "'": "04040000000000", ".": "00000000000004", " ": "00000000000000",
}


def text_mask(text: str) -> np.ndarray:
    glyphs = []
    for ch in text:
        rows = bytes.fromhex(FONT_5X7.get(ch, FONT_5X7[" "]))
        glyphs.append(np.array([[(row >> (4 - b)) & 1 for b in range(5)] + [0] for row in rows], dtype=bool))
    return np.concatenate(glyphs, axis=1) if glyphs else np.zeros((7, 0), dtype=bool)


def dilate(mask: np.ndarray) -> np.ndarray:
    out = mask.copy()
    out[1:, :] |= mask[:-1, :]
    out[:-1, :] |= mask[1:, :]
    out[:, 1:] |= mask[:, :-1]
    out[:, :-1] |= mask[:, 1:]
    out[1:, 1:] |= mask[:-1, :-1]
    out[:-1, :-1] |= mask[1:, 1:]
    out[1:, :-1] |= mask[:-1, 1:]
    out[:-1, 1:] |= mask[1:, :-1]
    return out


def write_png(path: Path, rgb: np.ndarray) -> None:
    h, w, _ = rgb.shape
    raw = np.concatenate([np.zeros((h, 1), dtype=np.uint8), rgb.reshape(h, w * 3)], axis=1).tobytes()

    def chunk(tag: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b"")
    path.write_bytes(png)


def render_preview(path: Path) -> None:
    """Ukraine-focused 30 arc-second hillshade in the pack projection, with vectors read back from the staged pack."""
    elev = np.frombuffer((STAGE / "relief_ukraine_30s.i16le.bin").read_bytes(), dtype="<i2").reshape(U_ROWS, U_COLS)
    mask = np.frombuffer((STAGE / "relief_ukraine_30s_mask.u8.bin").read_bytes(), dtype=np.uint8).reshape(U_ROWS, U_COLS)
    has_tile, land = (mask & MASK_TILE) > 0, (mask & MASK_LAND) > 0

    z = np.where(has_tile, elev, 0).astype(np.float64)
    lat = np.radians(U_NORTH - (np.arange(U_ROWS) + 0.5) / 120.0)
    metres_per_cell_y = 926.6
    gy, gx = np.gradient(z)
    exaggeration = 10.0
    dzdx = exaggeration * gx / (metres_per_cell_y * np.cos(lat))[:, None]  # eastward slope
    dzdy = exaggeration * -gy / metres_per_cell_y  # northward slope
    norm = np.sqrt(dzdx**2 + dzdy**2 + 1.0)
    az, alt = math.radians(315.0), math.radians(45.0)  # light from the north-west
    light = (math.sin(az) * math.cos(alt), math.cos(az) * math.cos(alt), math.sin(alt))
    shade = (-dzdx * light[0] - dzdy * light[1] + light[2]) / norm
    shade = np.clip(0.30 + shade / math.sin(alt) * 0.70, 0.25, 1.35)

    stops = [-30, 0, 80, 180, 350, 700, 1200, 1800, 2600]
    colours = np.array(
        [(104, 150, 96), (118, 164, 104), (160, 192, 120), (206, 212, 146), (226, 204, 140),
         (198, 160, 108), (160, 120, 92), (188, 172, 164), (250, 250, 250)], dtype=np.float64)
    rgb = np.stack([np.interp(z, stops, colours[:, i]) for i in range(3)], axis=-1) * shade[..., None]
    rgb[has_tile & ~land] = (126, 152, 172)  # water inside a source tile
    rgb[~has_tile] = (84, 104, 124)  # no source tile (open sea)
    rgb[~has_tile & land] = (200, 60, 200)  # land without elevation: should be rare

    # Pack projection: equirectangular with standard parallel 50N -> stretch rows by 1/cos(50).
    out_h = round(U_ROWS / math.cos(math.radians(50.0)))
    src_row = (np.arange(out_h) + 0.5) * U_ROWS / out_h - 0.5
    i0 = np.clip(np.floor(src_row).astype(int), 0, U_ROWS - 1)
    i1 = np.clip(i0 + 1, 0, U_ROWS - 1)
    frac = np.clip(src_row - i0, 0, 1)[:, None, None]
    img = rgb[i0] * (1 - frac) + rgb[i1] * frac
    transform = Affine((U_EAST - U_WEST) / U_COLS, 0, U_WEST, 0, -(U_NORTH - U_SOUTH) / out_h, U_NORTH)

    def load(name):
        return json.loads((STAGE / name).read_text("utf-8"))["features"]

    def deg(points):
        return [(x / COORD_SCALE, y / COORD_SCALE) for x, y in points]

    def burn(shapes, all_touched):
        shapes = [s for s in shapes if not s.is_empty]
        if not shapes:
            return np.zeros((out_h, U_COLS), dtype=bool)
        return rasterio.features.rasterize(
            shapes, out_shape=(out_h, U_COLS), transform=transform, all_touched=all_touched, dtype="uint8"
        ).astype(bool)

    lakes = burn([Polygon(deg(p[0]), [deg(r) for r in p[1:]]) for f in load("lakes.json") for p in f["polygons"]], False)
    img[lakes] = (96, 140, 196)
    rivers = burn(
        [LineString(deg(l)) for f in load("rivers.json") if int(f["props"].get("scalerank", "9")) <= 6 for l in f["lines"]],
        True,
    )
    img[rivers] = img[rivers] * 0.35 + np.array((40, 90, 190)) * 0.65
    roads = burn([LineString(deg(l)) for f in load("roads_ukr.json") for l in f["lines"]], True)
    img[roads] = (214, 120, 40)
    oblast_lines = burn(
        [LineString(deg(r)) for f in load("oblasts_ukr.json") for p in f["polygons"] for r in p], True
    )
    img[oblast_lines] = img[oblast_lines] * 0.4 + np.array((90, 30, 90)) * 0.6
    countries = load("countries_ukr.json")
    neighbours = burn(
        [LineString(deg(r)) for f in countries if f["id"] != "UKR" for p in f["polygons"] for r in p], True
    )
    img[neighbours] = (120, 120, 120)  # neighbouring countries: muted
    ukraine = burn([LineString(deg(r)) for f in countries if f["id"] == "UKR" for p in f["polygons"] for r in p], True)
    img[dilate(ukraine)] = (20, 20, 20)  # Ukraine's own border: prominent

    in_box = [
        f for f in load("places.json")
        if U_WEST * COORD_SCALE <= f["point"][0] <= U_EAST * COORD_SCALE
        and U_SOUTH * COORD_SCALE <= f["point"][1] <= U_NORTH * COORD_SCALE
    ]
    places = sorted(in_box, key=lambda f: (-int(f["props"].get("pop_max", "0")), f["id"]))[:45]
    for f in places:
        col, row = ~transform * (f["point"][0] / COORD_SCALE, f["point"][1] / COORD_SCALE)
        col, row = int(col), int(row)
        img[max(0, row - 3) : row + 4, max(0, col - 3) : col + 4] = (255, 255, 255)
        img[max(0, row - 2) : row + 3, max(0, col - 2) : col + 3] = (210, 30, 30)
        label = f["name"].translate(str.maketrans("ŁłĐđØø", "LlDdOo"))
        label = unicodedata.normalize("NFKD", label).encode("ascii", "ignore").decode().upper()
        glyph = np.pad(text_mask(label), 1)
        gh, gw = glyph.shape
        top, left = min(max(0, row - 4), out_h - gh), min(col + 6, U_COLS - gw)
        if left < 0:
            continue
        window = img[top : top + gh, left : left + gw]
        window[dilate(glyph)] = (255, 255, 255)
        window[glyph] = (0, 0, 0)

    path.parent.mkdir(parents=True, exist_ok=True)
    write_png(path, np.clip(np.rint(img), 0, 255).astype(np.uint8))
    log(f"QA preview: {path} ({U_COLS} x {out_h} px, not part of the pack)")


# --------------------------------------------------------------------------------------
# Main
# --------------------------------------------------------------------------------------


def main() -> int:
    started = time.time()
    log(f"atlas-prep: building pack '{PACK_ID}' into {OUT}")
    log(f"  rasterio {rasterio.__version__} (GDAL {rasterio.__gdal_version__}), numpy {np.__version__}, "
        f"shapely {shapely.__version__} (GEOS {shapely.geos_version_string})")
    for d in (NE_CACHE, TILE_CACHE, STAGE, OUT):
        d.mkdir(parents=True, exist_ok=True)

    log("Natural Earth inputs")
    inputs = [fetch_whole_file(f"{NE_BASE}{stem}.geojson", NE_CACHE / f"{stem}.geojson", sha) for stem, sha in NE_FILES.items()]

    log(f"  [{lap()}]")
    log("Copernicus DEM GLO-90 inputs")
    present, missing, tile_list_input = prepare_dem_cache()
    inputs.append(tile_list_input)
    check_retrieval_date()

    log(f"  [{lap()}]")
    log("Relief")
    elev, tile_valid = build_relief(REGION, present)
    metas = [json.loads((TILE_CACHE / f"{name}.json").read_text("utf-8")) for name in present]
    for meta in metas:
        inputs.append({"url": meta["url"], "bytes": meta["bytes_fetched"], "etag": meta["etag"]})
    inputs.sort(key=lambda item: item["url"])
    tile_bytes = sum(m["bytes_fetched"] for m in metas)
    object_dates = sorted({parsedate_to_datetime(m["last_modified"]).strftime("%Y-%m-%d") for m in metas})
    shapes = sorted({tuple(m["overview_shape"]) for m in metas})
    log(f"  tiles expected {len(present) + len(missing)}, present {len(present)}, missing {len(missing)}")
    log(f"  overview shapes (rows, cols): {shapes}; S3 object dates: {object_dates}")
    log(f"  bytes fetched from DEM tiles (range requests): {tile_bytes:,} in {sum(m['range_requests'] for m in metas)} requests")
    log(f"  60 arc-second regional grid [{lap()}]")
    elev_u, tile_valid_u = build_relief(UKRAINE, present)
    log(f"  30 arc-second Ukraine grid, {U_COLS} x {U_ROWS} [{lap()}]")

    log(f"  [{lap()}]")
    log("Vector layers")
    land = build_land_mask(REGION)
    land_u = build_land_mask(UKRAINE)
    log(f"  land masks [{lap()}]")
    mask = (tile_valid.astype(np.uint8) * MASK_TILE) | (land.astype(np.uint8) * MASK_LAND)
    mask_u = (tile_valid_u.astype(np.uint8) * MASK_TILE) | (land_u.astype(np.uint8) * MASK_LAND)
    layers = [build_countries(variant, stem) for variant, stem in COUNTRY_VARIANTS]
    layers += [build_lakes(), build_rivers(), build_places(), build_oblasts(), build_roads(ukraine_polygon())]
    log(f"  layers [{lap()}]")
    layer_entries = []
    for layer, (variant, _) in zip(layers, COUNTRY_VARIANTS + [(None, None)] * 5):
        check_layer_format(layer)
        entry = {"id": layer["layer_id"], "asset": f"{layer['layer_id']}.json", "geometry": layer["geometry"]}
        if variant:
            entry["variant"] = variant
        entry["feature_count"] = len(layer["features"])
        layer_entries.append(entry)

    files = {f"{layer['layer_id']}.json": layer_bytes(layer) for layer in layers}
    files["relief_60s.i16le.bin"] = elev.tobytes()
    files["relief_mask.u8.bin"] = mask.tobytes()
    files["relief_ukraine_30s.i16le.bin"] = elev_u.tobytes()
    files["relief_ukraine_30s_mask.u8.bin"] = mask_u.tobytes()
    files["ATTRIBUTION.md"] = attribution_md(len(present), len(missing)).encode("utf-8")
    assert len(files["relief_60s.i16le.bin"]) == COLS * ROWS * 2 and len(files["relief_mask.u8.bin"]) == COLS * ROWS
    assert len(files["relief_ukraine_30s.i16le.bin"]) == U_COLS * U_ROWS * 2
    assert len(files["relief_ukraine_30s_mask.u8.bin"]) == U_COLS * U_ROWS
    assets = [
        {"path": name, "bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}
        for name, data in sorted(files.items())
    ]
    manifest = build_manifest(layer_entries, present, missing, inputs, assets)
    files["manifest.json"] = (json.dumps(manifest, indent=2, ensure_ascii=False) + "\n").encode("utf-8")
    for stale in STAGE.iterdir():
        stale.unlink()
    for name, data in files.items():
        (STAGE / name).write_bytes(data)

    # All checks run on the staged files; a failure leaves the pack in OUT untouched.
    check_relief(elev, mask)
    check_relief_detail(elev_u, mask_u, elev)
    check_countries()
    check_oblasts()
    check_ukrainian_places()
    check_places()
    for entry in layer_entries:
        log(f"  layer {entry['id']}: {entry['feature_count']} features")
    log(f"  checks [{lap()}]")
    render_preview(CACHE / "preview.png")
    log(f"  [{lap()}]")

    for name, data in files.items():
        (OUT / name).write_bytes(data)
    stray = sorted(p.name for p in OUT.iterdir() if p.name not in files)
    if stray:
        log(f"  WARNING: files in the pack directory that this script did not write: {stray}")

    log("Pack files")
    for name in sorted(files):
        data = files[name]
        log(f"  {hashlib.sha256(data).hexdigest()}  {len(data):>9,}  {name}")
    log(f"  total pack size: {sum(len(d) for d in files.values()):,} bytes in {len(files)} files")
    log(f"  content_hash: {manifest['content_hash']}")
    total_inputs = sum(item["bytes"] for item in inputs)
    log(f"Input bytes recorded in the manifest (whole files + DEM range reads): {total_inputs:,}")
    log(f"Bytes downloaded in this run: {Net.bytes_received:,} in {Net.requests} requests")
    log(f"Wall time: {time.time() - started:.1f} s")
    return 0


if __name__ == "__main__":
    sys.exit(main())
