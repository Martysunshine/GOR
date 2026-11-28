#!/usr/bin/env python3
"""Build a real-terrain exercise pack (``kind: real_terrain``) for an area in Ukraine.

One-time data preprocessing (decision D-22: the desktop app stays network-free; this
tool is the only thing that touches the network). Run, for example::

    tools\\area-prep\\.venv\\Scripts\\python -I tools\\area-prep\\prepare_area.py ^
        --id ukraine-<place>-power --title "..." --bbox W,S,E,N

Inputs (downloaded once into ``tools/area-prep/cache/<id>/``, which is git-ignored):

* Copernicus DEM GLO-30 COG tile(s) from the credential-free AWS Open Data bucket
  ``copernicus-dem-30m``. GLO-30 is a **digital surface model**: heights include
  vegetation and buildings. Heights are metres above the EGM2008 geoid.
* OpenStreetMap via the Overpass API, one request per feature class; the raw JSON is
  cached and reused, so a re-run with a complete cache makes no network request and
  writes byte-identical files.

Output: ``assets/exercises/<id>/`` (manifest.json, world.json, terrain/*.i16le,
ATTRIBUTION.md) in exactly the layout ``gor_exercise::ExercisePack`` reads, plus
``fixtures/real-terrain/<id>.summary.json`` and ``cache/<id>/preview.png``.

Scope: civilian infrastructure inspection only. Anything tagged ``military=*``, any
``landuse=military`` area (and a buffer round it) and ``building=bunker|military`` is
excluded; operator names are never copied.
"""

from __future__ import annotations

import argparse
import hashlib
import heapq
import http.client
import json
import math
import re
import shutil
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from collections import defaultdict
from datetime import date
from pathlib import Path

import numpy as np
import rasterio
import rasterio.merge
import rasterio.windows
import shapely
from pyproj import Transformer
from shapely.geometry import LineString, MultiPoint, Point, Polygon
from shapely.ops import substring, unary_union
from shapely.strtree import STRtree

TOOL_VERSION = "1"
GENERATOR = f"tools/area-prep/prepare_area.py v{TOOL_VERSION}"
USER_AGENT = "gor-area-prep/1.0"

# --------------------------------------------------------------------------------------
# Fixed parameters of the lattice (the frozen contract: gor_core::terrain::ChunkSpec)
# --------------------------------------------------------------------------------------
CELL_MM = 30_000  # one GLO-30 post is about 30 m
CELLS_PER_SIDE = 64
Z_QUANTUM_MM = 100
Z_MIN_MM = -100_000
Z_MAX_MM = 3_000_000
CHUNK_MM = CELL_MM * CELLS_PER_SIDE  # 1920 m

# Entity limits
MIN_BUILDING_M2 = 12.0
MAX_BUILDING_M2 = 2000.0
DEFAULT_BUILDING_H_M = 6.0
LEVEL_H_M = 3.0
TOWER_DEFAULT_H_M = 30.0
POLE_DEFAULT_H_M = 9.0
TOWER_RADIUS_MM = 400
POLE_RADIUS_MM = 150
POLE_SPACING_M = 100.0
MAX_POLES = 300
MAX_BUILDINGS = 2500
MILITARY_BUFFER_M = 150.0

# Route / air path
ROUTE_MIN_M = 4000.0
ROUTE_MAX_M = 8000.0
SEGMENT_MAX_M = 990.0  # contract: at most 1 km per segment, with margin for integer rounding
MIN_VERTEX_SPACING_M = 5.0
SIMPLIFY_TOL_M = 1.0
AIR_MIN_TOWERS = 8
AIR_CLEARANCE_M = 45.0  # nominal height above the surface under a waypoint
AIR_REQUIRED_M = 42.0  # leg clearance this tool enforces (the pack test requires >= 40 m)
AIR_SAMPLE_M = 8.0
STOP_DWELL_TICKS = 5
STOP_SPACING_M = 150.0
MAX_STOPS = 12

ROAD_CLASSES = ("trunk", "primary", "secondary", "tertiary", "unclassified", "residential")
DEPOT_BUILDINGS = {"industrial", "warehouse", "service"}
EXCLUDED_BUILDINGS = {"bunker", "military"}

DEM_BASE = "https://copernicus-dem-30m.s3.amazonaws.com/"
DEM_LICENCE_URL = (
    "https://dataspace.copernicus.eu/sites/default/files/media/files/2025-06/"
    "copernicus_contributing_mission_data_access_v2_cop_dem_licenses.pdf"
)
OVERPASS_URL = "https://overpass-api.de/api/interpreter"
HTTP_TIMEOUT_S = 60
HTTP_ATTEMPTS = 6

# Quoted from "Licence for Copernicus DEM instance COP-DEM-GLO-30-F Global 30m Full, Free & Open"
# (Licence for the use of the Copernicus WorldDEM-30), Article 6(b) and 6(c), in the PDF at
# DEM_LICENCE_URL (the same PDF tools/atlas-prep cached; read 2026-11-28 with pypdf).
DEM_CREDIT = (
    "produced using Copernicus WorldDEM-30 © DLR e.V. 2010-2014 and © Airbus Defence and "
    "Space GmbH 2014-2018 provided under COPERNICUS by the European Union and ESA; all rights reserved"
)
DEM_NOTICE = (
    "The organisations in charge of the Copernicus programme by law or by delegation do not "
    "incur any liability for any use of the Copernicus WorldDEM-30"
)
OSM_CREDIT = "© OpenStreetMap contributors (ODbL 1.0)"

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent


def log(msg: str = "") -> None:
    # Console code pages (e.g. cp1250) cannot print Cyrillic OSM names: never fail on output.
    try:
        print(msg, flush=True)
    except UnicodeEncodeError:
        print(msg.encode("ascii", "replace").decode("ascii"), flush=True)


# --------------------------------------------------------------------------------------
# Network (generic User-Agent, retries with exponential backoff)
# --------------------------------------------------------------------------------------

_TRANSIENT = (urllib.error.URLError, http.client.HTTPException, TimeoutError, ConnectionError, OSError)


def http_get(url: str, data: bytes | None = None, attempts: int = HTTP_ATTEMPTS) -> bytes:
    last: Exception | None = None
    for attempt in range(attempts):
        try:
            req = urllib.request.Request(url, data=data, headers={"User-Agent": USER_AGENT, "Accept": "*/*"})
            with urllib.request.urlopen(req, timeout=HTTP_TIMEOUT_S) as resp:
                return resp.read()
        except urllib.error.HTTPError as e:
            last = e
            if e.code not in (408, 429, 500, 502, 503, 504):
                raise
        except _TRANSIENT as e:
            last = e
        delay = min(120, 5 * 2**attempt)
        log(f"    retry {attempt + 1}/{HTTP_ATTEMPTS} in {delay}s ({last})")
        time.sleep(delay)
    raise RuntimeError(f"{url}: giving up after {attempts} attempts: {last}")


def download_file(url: str, dest: Path) -> None:
    """Stream a large file to ``dest`` (written via a .part file), with retries."""
    last: Exception | None = None
    for attempt in range(HTTP_ATTEMPTS):
        part = dest.with_suffix(dest.suffix + ".part")
        try:
            req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
            with urllib.request.urlopen(req, timeout=HTTP_TIMEOUT_S) as resp, open(part, "wb") as f:
                want = resp.headers.get("Content-Length")
                n = 0
                while chunk := resp.read(1 << 20):
                    f.write(chunk)
                    n += len(chunk)
            if want is not None and int(want) != n:
                raise RuntimeError(f"short download: {n} of {want} bytes")
            part.replace(dest)
            return
        except urllib.error.HTTPError as e:
            last = e
            if e.code not in (408, 429, 500, 502, 503, 504):
                raise
        except (*_TRANSIENT, RuntimeError) as e:
            last = e
        delay = min(120, 5 * 2**attempt)
        log(f"    retry {attempt + 1}/{HTTP_ATTEMPTS} in {delay}s ({last})")
        time.sleep(delay)
    raise RuntimeError(f"{url}: giving up after {HTTP_ATTEMPTS} attempts: {last}")


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while chunk := f.read(1 << 20):
            h.update(chunk)
    return h.hexdigest()


# --------------------------------------------------------------------------------------
# The local frame
# --------------------------------------------------------------------------------------


class Frame:
    """Local transverse Mercator: x east, y north, metres from the origin.

    ``+proj=tmerc +lat_0=<olat> +lon_0=<olon> +k=1 +x_0=0 +y_0=0 +ellps=WGS84 +units=m``
    with the origin rounded to 1e-7 degree so the frame can be rebuilt from the manifest.
    Grid north differs from true north by at most ~0.07 degree across a 6 km area; every
    layer (terrain, OSM) uses the same frame, so they stay registered with each other.
    """

    def __init__(self, origin_lon_e7: int, origin_lat_e7: int):
        self.lon0 = origin_lon_e7 / 1e7
        self.lat0 = origin_lat_e7 / 1e7
        self.proj = (
            f"+proj=tmerc +lat_0={self.lat0:.7f} +lon_0={self.lon0:.7f} +k=1 +x_0=0 +y_0=0 "
            "+ellps=WGS84 +units=m +no_defs"
        )
        self._fwd = Transformer.from_crs("EPSG:4326", self.proj, always_xy=True)
        self._inv = Transformer.from_crs(self.proj, "EPSG:4326", always_xy=True)

    def to_local(self, lon, lat):
        x, y = self._fwd.transform(np.asarray(lon, dtype=float), np.asarray(lat, dtype=float))
        return np.asarray(x), np.asarray(y)

    def to_lonlat(self, x, y):
        lon, lat = self._inv.transform(np.asarray(x, dtype=float), np.asarray(y, dtype=float))
        return np.asarray(lon), np.asarray(lat)


# --------------------------------------------------------------------------------------
# Elevation: Copernicus DEM GLO-30
# --------------------------------------------------------------------------------------


def tile_name(lat: int, lon: int) -> str:
    ns = "N" if lat >= 0 else "S"
    ew = "E" if lon >= 0 else "W"
    return f"Copernicus_DSM_COG_10_{ns}{abs(lat):02d}_00_{ew}{abs(lon):03d}_00_DEM"


def fetch_tile(name: str, cache: Path, offline: bool) -> Path:
    dest = cache / "dem" / f"{name}.tif"
    if dest.exists():
        return dest
    if offline:
        raise SystemExit(f"--offline: DEM tile {dest} is not cached")
    dest.parent.mkdir(parents=True, exist_ok=True)
    url = f"{DEM_BASE}{name}/{name}.tif"
    log(f"  downloading {url}")
    t0 = time.time()
    download_file(url, dest)
    log(f"    {dest.stat().st_size:,} bytes in {time.time() - t0:.1f} s")
    return dest


def read_dem_region(tiles: list[Path], lon_min, lon_max, lat_min, lat_max):
    """Return ``(array float32, left, top, dx, dy)`` covering the lon/lat range (+2 px margin)."""
    if len(tiles) == 1:
        with rasterio.open(tiles[0]) as ds:
            t = ds.transform
            dx, dy = t.a, -t.e
            c0 = max(0, math.floor((lon_min - t.c) / dx) - 2)
            c1 = min(ds.width, math.ceil((lon_max - t.c) / dx) + 3)
            r0 = max(0, math.floor((t.f - lat_max) / dy) - 2)
            r1 = min(ds.height, math.ceil((t.f - lat_min) / dy) + 3)
            win = rasterio.windows.Window(c0, r0, c1 - c0, r1 - r0)
            arr = ds.read(1, window=win).astype(np.float32)
            wt = ds.window_transform(win)
            return arr, wt.c, wt.f, dx, dy
    # Several tiles: mosaic at 1 arc-second (the finest GLO-30 post), nearest neighbour.
    res = 1.0 / 3600.0
    datasets = [rasterio.open(p) for p in tiles]
    try:
        bounds = (lon_min - 3 * res, lat_min - 3 * res, lon_max + 3 * res, lat_max + 3 * res)
        arr, tr = rasterio.merge.merge(datasets, bounds=bounds, res=(res, res), nodata=np.nan, dtype="float32")
    finally:
        for d in datasets:
            d.close()
    return arr[0].astype(np.float32), tr.c, tr.f, tr.a, -tr.e


def bilinear(arr, left, top, dx, dy, lon, lat):
    colf = (lon - left) / dx - 0.5
    rowf = (top - lat) / dy - 0.5
    c0 = np.floor(colf).astype(np.int64)
    r0 = np.floor(rowf).astype(np.int64)
    fc = colf - c0
    fr = rowf - r0
    h, w = arr.shape
    if c0.min() < 0 or r0.min() < 0 or c0.max() + 1 >= w or r0.max() + 1 >= h:
        raise RuntimeError("DEM region does not cover the requested area (edge of the tile data)")
    a = arr[r0, c0].astype(np.float64)
    b = arr[r0, c0 + 1].astype(np.float64)
    c = arr[r0 + 1, c0].astype(np.float64)
    d = arr[r0 + 1, c0 + 1].astype(np.float64)
    return (a * (1 - fc) + b * fc) * (1 - fr) + (c * (1 - fc) + d * fc) * fr


# --------------------------------------------------------------------------------------
# OpenStreetMap via Overpass
# --------------------------------------------------------------------------------------


def overpass(cls: str, body: str, bbox: tuple[float, float, float, float], cache: Path, offline: bool) -> dict:
    """One request per feature class; the raw response is cached byte for byte."""
    path = cache / "osm" / f"{cls}.json"
    if path.exists():
        return json.loads(path.read_bytes())
    if offline:
        raise SystemExit(f"--offline: OSM class '{cls}' is not cached ({path})")
    s, w, n, e = bbox
    query = f"[out:json][timeout:60][bbox:{s:.7f},{w:.7f},{n:.7f},{e:.7f}];{body}"
    log(f"  Overpass: {cls}")
    last: Exception | None = None
    for attempt in range(HTTP_ATTEMPTS):
        try:
            raw = http_get(OVERPASS_URL, urllib.parse.urlencode({"data": query}).encode(), attempts=1)
            doc = json.loads(raw)
            remark = str(doc.get("remark", ""))
            if "elements" not in doc or "runtime error" in remark or "timed out" in remark:
                raise RuntimeError(f"Overpass reported: {remark or 'no elements'}")
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(raw)
            log(f"    {len(doc['elements'])} elements, {len(raw):,} bytes")
            time.sleep(3)  # be polite between classes
            return doc
        except (RuntimeError, ValueError, *_TRANSIENT) as ex:
            last = ex
            delay = min(120, 8 * 2**attempt)
            log(f"    retry {attempt + 1}/{HTTP_ATTEMPTS} in {delay}s ({ex})")
            time.sleep(delay)
    raise RuntimeError(f"Overpass class '{cls}': giving up: {last}")


OSM_CLASSES = {
    "towers": 'node["power"="tower"];out;',
    "poles": 'node["power"="pole"];out;',
    "lines": 'way["power"~"^(line|minor_line)$"];out geom;',
    "substations": 'nwr["power"="substation"];out center tags;',
    "buildings": 'way["building"];out geom;',
    "roads": 'way["highway"~"^(' + "|".join(ROAD_CLASSES) + ')$"];out geom;',
    "places": 'node["place"~"^(city|town|village|hamlet|suburb)$"];out;',
    "military": '(nwr["military"];nwr["landuse"="military"];nwr["building"="bunker"];nwr["building"="military"];);out geom tags;',
}


# --------------------------------------------------------------------------------------
# Small helpers
# --------------------------------------------------------------------------------------


def parse_metres(value: str | None) -> float | None:
    if not value:
        return None
    m = re.fullmatch(r"\s*(\d+(?:[.,]\d+)?)\s*(?:m)?\s*", value)
    return float(m.group(1).replace(",", ".")) if m else None


def quantise_mm(metres: float, lo_m: float, hi_m: float) -> int:
    """Metres to integer millimetres on the 0.1 m height quantum, clamped to [lo, hi]."""
    m = min(max(metres, lo_m), hi_m)
    return int(round(m * 10)) * 100


def name_of(tags: dict) -> str:
    """Display name: ``name:en`` or ``name`` or ``ref``; never an operator."""
    for key in ("name:en", "name", "ref"):
        v = tags.get(key)
        if v:
            return str(v).strip()[:120]
    return ""


def stable_json(obj, indent: int | None = 2) -> bytes:
    seps = (",", ": ") if indent else (",", ":")
    return (json.dumps(obj, indent=indent, sort_keys=True, ensure_ascii=False, separators=seps) + "\n").encode("utf-8")


def mm(v: float) -> int:
    return int(round(v * 1000.0))


class Terrain:
    """The stored heights and the exact integer bilinear used by ``Terrain::height_mm_at``."""

    def __init__(self, q: np.ndarray, i0: int, j0: int):
        self.q = q.astype(np.int64)  # [j, i], south row first
        self.i0, self.j0 = i0, j0  # global sample index of q[0, 0]

    def height_mm_at(self, x_mm: int, y_mm: int) -> int:
        i, fx = divmod(x_mm, CELL_MM)
        j, fy = divmod(y_mm, CELL_MM)
        i -= self.i0
        j -= self.j0
        acc = 0
        for di, dj, w in ((0, 0, (CELL_MM - fx) * (CELL_MM - fy)), (1, 0, fx * (CELL_MM - fy)),
                          (0, 1, (CELL_MM - fx) * fy), (1, 1, fx * fy)):
            if w:
                acc += int(self.q[j + dj, i + di]) * Z_QUANTUM_MM * w
        denom = CELL_MM * CELL_MM
        return (acc + denom // 2) // denom if acc >= 0 else -((-acc + denom // 2) // denom)


# --------------------------------------------------------------------------------------
# Main build
# --------------------------------------------------------------------------------------


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--id", required=True, help="pack id, e.g. ukraine-fastiv-power")
    ap.add_argument("--title", required=True)
    ap.add_argument("--bbox", required=True, help="W,S,E,N in degrees; grown to whole 1.92 km chunks from the origin")
    ap.add_argument("--origin", help="lon,lat of the local origin (default: south-west corner of the bbox)")
    ap.add_argument("--out", help="pack directory (default assets/exercises/<id>)")
    ap.add_argument("--cache", help="cache directory (default tools/area-prep/cache/<id>)")
    ap.add_argument("--fixture", help="summary json path (default fixtures/real-terrain/<id>.summary.json)")
    ap.add_argument("--retrieved", help="YYYY-MM-DD baked into the manifest (default: date stored in the cache)")
    ap.add_argument("--max-buildings", type=int, default=MAX_BUILDINGS)
    ap.add_argument("--offline", action="store_true", help="fail instead of using the network")
    args = ap.parse_args()

    pack_id = args.id
    west, south, east, north = (float(v) for v in args.bbox.split(","))
    if not (west < east and south < north):
        raise SystemExit("--bbox must be W,S,E,N with W<E and S<N")
    if args.origin:
        o_lon, o_lat = (float(v) for v in args.origin.split(","))
    else:
        o_lon, o_lat = west, south
    out_dir = Path(args.out) if args.out else REPO / "assets" / "exercises" / pack_id
    cache = Path(args.cache) if args.cache else HERE / "cache" / pack_id
    fixture_path = Path(args.fixture) if args.fixture else REPO / "fixtures" / "real-terrain" / f"{pack_id}.summary.json"
    cache.mkdir(parents=True, exist_ok=True)

    # Retrieval date: fixed on the first run and stored with the cache, so reruns are identical.
    meta_path = cache / "retrieved.json"
    if args.retrieved:
        retrieved = args.retrieved
    elif meta_path.exists():
        retrieved = json.loads(meta_path.read_text())["retrieved"]
    else:
        retrieved = date.today().isoformat()
    meta_path.write_text(json.dumps({"retrieved": retrieved}) + "\n")

    # ---- frame and grid ------------------------------------------------------------
    o_lon_e7, o_lat_e7 = round(o_lon * 1e7), round(o_lat * 1e7)
    frame = Frame(o_lon_e7, o_lat_e7)
    cx_, cy_ = frame.to_local([west, east, west, east], [south, south, north, north])
    cx0 = math.floor(cx_.min() / (CHUNK_MM / 1000.0))
    cx1 = math.ceil(cx_.max() / (CHUNK_MM / 1000.0)) - 1
    cy0 = math.floor(cy_.min() / (CHUNK_MM / 1000.0))
    cy1 = math.ceil(cy_.max() / (CHUNK_MM / 1000.0)) - 1
    nx, ny = cx1 - cx0 + 1, cy1 - cy0 + 1
    rect_mm = (cx0 * CHUNK_MM, cy0 * CHUNK_MM, (cx1 + 1) * CHUNK_MM, (cy1 + 1) * CHUNK_MM)  # x0,y0,x1,y1
    rx0, ry0, rx1, ry1 = (v / 1000.0 for v in rect_mm)
    corners_lon, corners_lat = frame.to_lonlat([rx0, rx1, rx0, rx1], [ry0, ry0, ry1, ry1])
    cov_w = math.floor(corners_lon.min() * 1e7)
    cov_e = math.ceil(corners_lon.max() * 1e7)
    cov_s = math.floor(corners_lat.min() * 1e7)
    cov_n = math.ceil(corners_lat.max() * 1e7)
    log(f"Pack {pack_id}: {nx} x {ny} chunks of {CHUNK_MM / 1e6:.2f} km -> {nx * CHUNK_MM / 1e6:.2f} x {ny * CHUNK_MM / 1e6:.2f} km")
    log(f"  covered lon/lat box: {cov_w / 1e7:.5f},{cov_s / 1e7:.5f} .. {cov_e / 1e7:.5f},{cov_n / 1e7:.5f}")

    def inside(x_m: float, y_m: float, margin: float = 0.0) -> bool:
        return rx0 + margin <= x_m < rx1 - margin and ry0 + margin <= y_m < ry1 - margin

    # ---- elevation -------------------------------------------------------------------
    log("Elevation: Copernicus DEM GLO-30")
    n_i = nx * CELLS_PER_SIDE + 1
    n_j = ny * CELLS_PER_SIDE + 1
    gx = (cx0 * CELLS_PER_SIDE + np.arange(n_i)) * (CELL_MM / 1000.0)
    gy = (cy0 * CELLS_PER_SIDE + np.arange(n_j)) * (CELL_MM / 1000.0)
    GX, GY = np.meshgrid(gx, gy)  # [j, i]
    glon, glat = frame.to_lonlat(GX, GY)
    tile_names = sorted(
        {tile_name(int(math.floor(la)), int(math.floor(lo))) for la in (glat.min(), glat.max()) for lo in (glon.min(), glon.max())}
    )
    tile_paths = [fetch_tile(n, cache, args.offline) for n in tile_names]
    tile_info = [{"name": n, "bytes": p.stat().st_size, "sha256": sha256_file(p)} for n, p in zip(tile_names, tile_paths)]
    arr, left, top, ddx, ddy = read_dem_region(tile_paths, glon.min(), glon.max(), glat.min(), glat.max())
    if not np.isfinite(arr).all():
        raise SystemExit("DEM has no-data cells inside the area; choose another area")
    heights_m = bilinear(arr, left, top, ddx, ddy, glon, glat)
    q = np.rint(heights_m * 10.0).astype(np.int64)  # 0.1 m quanta (z_quantum_mm = 100)
    qmin, qmax = int(q.min()), int(q.max())
    if qmin * Z_QUANTUM_MM < Z_MIN_MM or qmax * Z_QUANTUM_MM > Z_MAX_MM:
        raise SystemExit(f"heights {qmin / 10} .. {qmax / 10} m do not fit the pack range; widen z range in the tool")
    log(f"  heights {qmin / 10:.1f} .. {qmax / 10:.1f} m (surface, EGM2008), relief {(qmax - qmin) / 10:.1f} m, tiles {tile_names}")
    terrain = Terrain(q, cx0 * CELLS_PER_SIDE, cy0 * CELLS_PER_SIDE)

    # ---- OpenStreetMap ---------------------------------------------------------------
    log("OpenStreetMap: Overpass API")
    osm_bbox = (cov_s / 1e7 - 0.0005, cov_w / 1e7 - 0.0005, cov_n / 1e7 + 0.0005, cov_e / 1e7 + 0.0005)  # s,w,n,e
    osm = {c: overpass(c, body, osm_bbox, cache, args.offline) for c, body in OSM_CLASSES.items()}
    stamps = sorted({d.get("osm3s", {}).get("timestamp_osm_base", "") for d in osm.values()} - {""})
    osm_base = stamps[-1] if stamps else "unknown"
    log(f"  OSM data timestamp: {osm_base}")

    def project_nodes(geom):
        """geom: list of {lat, lon} or None -> list of (x_m, y_m) or None"""
        pts = [(g["lon"], g["lat"]) if g else None for g in geom]
        ok = [p for p in pts if p]
        if not ok:
            return [None] * len(pts)
        xs, ys = frame.to_local([p[0] for p in ok], [p[1] for p in ok])
        it = iter(zip(xs.tolist(), ys.tolist()))
        return [next(it) if p else None for p in pts]

    # ---- military exclusion -----------------------------------------------------------
    mil_shapes = []
    mil_features = 0
    for el in osm["military"]["elements"]:
        mil_features += 1
        geoms = []
        if el["type"] == "node":
            geoms.append(Point(*frame.to_local(el["lon"], el["lat"])))
        elif el["type"] == "way" and "geometry" in el:
            pts = [p for p in project_nodes(el["geometry"]) if p]
            if len(pts) >= 3 and pts[0] == pts[-1]:
                geoms.append(Polygon(pts))
            elif len(pts) >= 2:
                geoms.append(LineString(pts))
        elif el["type"] == "relation":
            for m in el.get("members", []):
                if "geometry" in m:
                    pts = [p for p in project_nodes(m["geometry"]) if p]
                    if len(pts) >= 2:
                        geoms.append(LineString(pts))
        for g in geoms:
            mil_shapes.append(g.buffer(MILITARY_BUFFER_M))
    mil_union = unary_union(mil_shapes) if mil_shapes else None
    log(f"  military/restricted features in the area (excluded with a {MILITARY_BUFFER_M:.0f} m buffer): {mil_features}")
    excluded: dict[str, list[int]] = defaultdict(list)

    def is_military(el, x: float | None, y: float | None) -> bool:
        tags = el.get("tags", {})
        if "military" in tags or tags.get("landuse") == "military" or tags.get("building") in EXCLUDED_BUILDINGS:
            return True
        return bool(mil_union is not None and x is not None and mil_union.contains(Point(x, y)))

    # ---- towers, poles, substations ---------------------------------------------------
    towers = {}  # osm id -> dict
    for el in osm["towers"]["elements"]:
        x, y = (float(v) for v in frame.to_local(el["lon"], el["lat"]))
        if not inside(x, y):
            continue
        if is_military(el, x, y):
            excluded["towers"].append(el["id"])
            continue
        tags = el.get("tags", {})
        h = parse_metres(tags.get("height")) or TOWER_DEFAULT_H_M
        towers[el["id"]] = {"id": el["id"], "x": x, "y": y, "tags": tags, "h_mm": quantise_mm(h, 8.0, 120.0)}
    log(f"  power=tower inside the area: {len(towers)}")

    poles_all = []
    for el in osm["poles"]["elements"]:
        x, y = (float(v) for v in frame.to_local(el["lon"], el["lat"]))
        if not inside(x, y):
            continue
        if is_military(el, x, y):
            excluded["poles"].append(el["id"])
            continue
        poles_all.append({"id": el["id"], "x": x, "y": y, "tags": el.get("tags", {})})
    poles_all.sort(key=lambda p: p["id"])
    kept_poles: list[dict] = []
    grid: dict[tuple[int, int], list[dict]] = defaultdict(list)
    for p in poles_all:
        gi, gj = int(p["x"] // POLE_SPACING_M), int(p["y"] // POLE_SPACING_M)
        near = any(
            math.hypot(p["x"] - o["x"], p["y"] - o["y"]) < POLE_SPACING_M
            for di in (-1, 0, 1)
            for dj in (-1, 0, 1)
            for o in grid[(gi + di, gj + dj)]
        )
        if not near:
            kept_poles.append(p)
            grid[(gi, gj)].append(p)
    log(f"  power=pole inside the area: {len(poles_all)}, after thinning to one per {POLE_SPACING_M:.0f} m: {len(kept_poles)}")

    substations = []
    for el in osm["substations"]["elements"]:
        if el["type"] == "node":
            lon, lat = el["lon"], el["lat"]
        elif "center" in el:
            lon, lat = el["center"]["lon"], el["center"]["lat"]
        else:
            continue
        x, y = (float(v) for v in frame.to_local(lon, lat))
        if not inside(x, y):
            continue
        if is_military(el, x, y):
            excluded["substations"].append(el["id"])
            continue
        substations.append({"id": el["id"], "x": x, "y": y, "tags": el.get("tags", {})})

    # ---- roads graph ------------------------------------------------------------------
    adj: dict[int, dict[int, float]] = defaultdict(dict)
    node_xy: dict[int, tuple[float, float]] = {}
    road_names: dict[int, str] = {}
    road_geoms = []  # for the preview
    for el in osm["roads"]["elements"]:
        if el["type"] != "way" or "geometry" not in el:
            continue
        pts = project_nodes(el["geometry"])
        ids = el.get("nodes", [])
        if len(ids) != len(pts):
            continue
        if is_military(el, None, None):
            excluded["roads"].append(el["id"])
            continue
        nm = el.get("tags", {}).get("name", "")
        seq = []
        for nid, p in zip(ids, pts):
            if p is None or not inside(*p):
                seq.append(None)
                continue
            if mil_union is not None and mil_union.contains(Point(*p)):
                seq.append(None)
                continue
            node_xy[nid] = p
            seq.append(nid)
        for a, b in zip(seq, seq[1:]):
            if a is None or b is None or a == b:
                continue
            d = math.dist(node_xy[a], node_xy[b])
            adj[a][b] = d
            adj[b][a] = d
            if nm:
                road_names[a] = nm
                road_names[b] = nm
        road_geoms.append([p for p in pts if p])

    def dijkstra(src: int):
        dist = {src: 0.0}
        prev: dict[int, int] = {}
        heap = [(0.0, src)]
        while heap:
            d, u = heapq.heappop(heap)
            if d > dist[u]:
                continue
            for v, w in adj[u].items():
                nd = d + w
                if nd < dist.get(v, math.inf) - 1e-9 or (abs(nd - dist.get(v, math.inf)) <= 1e-9 and u < prev.get(v, u + 1)):
                    dist[v] = nd
                    prev[v] = u
                    heapq.heappush(heap, (nd, v))
        return dist, prev

    seen: set[int] = set()
    best_route: list[int] | None = None
    best_len = 0.0
    for start in sorted(adj):
        if start in seen:
            continue
        d0, _ = dijkstra(start)
        seen.update(d0)
        u = max(sorted(d0), key=lambda n: (d0[n], -n))
        d1, p1 = dijkstra(u)
        v = max(sorted(d1), key=lambda n: (d1[n], -n))
        if d1[v] > best_len:
            path = [v]
            while path[-1] != u:
                path.append(p1[path[-1]])
            best_len, best_route = d1[v], path[::-1]
    if best_route is None or best_len < ROUTE_MIN_M:
        raise SystemExit(f"longest connected road chain is {best_len:.0f} m (< {ROUTE_MIN_M:.0f} m): choose another area")
    log(f"  longest connected road chain: {best_len:.0f} m, {len(best_route)} OSM nodes")

    # ---- air path along a real power line --------------------------------------------
    # One real OSM power=line way: the one with the most mapped towers in a contiguous run inside
    # the area (ways are never merged, so the flight follows exactly one mapped line).
    line_geoms = []
    best_run: list[int] = []
    best_run_key = (0, 0)
    best_run_way = 0
    for el in osm["lines"]["elements"]:
        if el["type"] != "way" or "geometry" not in el or el.get("tags", {}).get("power") != "line":
            continue
        if is_military(el, None, None):
            excluded["lines"].append(el["id"])
            continue
        pts = project_nodes(el["geometry"])
        ids = el.get("nodes", [])
        if len(ids) != len(pts):
            continue
        line_geoms.append([p for p in pts if p])
        run: list[int] = []
        runs: list[list[int]] = []
        for nid, p in zip(ids, pts):
            if p is None or not inside(*p):
                runs.append(run)
                run = []
            elif nid in towers:
                run.append(nid)
        runs.append(run)
        for r in runs:
            key = (len(r), -el["id"])
            if key > best_run_key:
                best_run_key, best_run, best_run_way = key, r, el["id"]
    air_towers = [towers[n] for n in best_run]
    # drop consecutive towers closer than 5 m (duplicates)
    cleaned = air_towers[:1]
    for t in air_towers[1:]:
        if math.dist((t["x"], t["y"]), (cleaned[-1]["x"], cleaned[-1]["y"])) >= 5.0:
            cleaned.append(t)
    air_towers = cleaned
    if len(air_towers) < AIR_MIN_TOWERS:
        raise SystemExit(f"best power line way has only {len(air_towers)} mapped towers in the area (< {AIR_MIN_TOWERS})")
    log(f"  power line: OSM way {best_run_way}, {len(air_towers)} mapped towers in a row")

    # ---- buildings --------------------------------------------------------------------
    b_candidates = []
    b_stats = defaultdict(int)
    for el in osm["buildings"]["elements"]:
        if el["type"] != "way" or "geometry" not in el:
            continue
        tags = el.get("tags", {})
        if tags.get("building") in EXCLUDED_BUILDINGS or "military" in tags:
            excluded["buildings"].append(el["id"])
            continue
        pts = project_nodes(el["geometry"])
        if any(p is None for p in pts) or len(pts) < 4 or pts[0] != pts[-1]:
            b_stats["open_or_clipped"] += 1
            continue
        try:
            poly = Polygon(pts)
            if not poly.is_valid:
                poly = poly.buffer(0)
            if poly.is_empty or poly.geom_type != "Polygon":
                b_stats["invalid"] += 1
                continue
        except Exception:
            b_stats["invalid"] += 1
            continue
        area = poly.area
        if area < MIN_BUILDING_M2:
            b_stats["too_small"] += 1
            continue
        if area > MAX_BUILDING_M2:
            b_stats["too_large"] += 1
            continue
        c = poly.centroid
        if not inside(c.x, c.y):
            b_stats["outside"] += 1
            continue
        if mil_union is not None and mil_union.contains(c):
            excluded["buildings"].append(el["id"])
            continue
        rect = poly.minimum_rotated_rectangle
        rc = list(rect.exterior.coords)
        e0 = (rc[1][0] - rc[0][0], rc[1][1] - rc[0][1])
        e1 = (rc[2][0] - rc[1][0], rc[2][1] - rc[1][1])
        l0, l1 = math.hypot(*e0), math.hypot(*e1)
        if l0 >= l1:
            long_v, long_l, short_l = e0, l0, l1
        else:
            long_v, long_l, short_l = e1, l1, l0
        if short_l < 1.5:
            b_stats["degenerate"] += 1
            continue
        yaw = math.degrees(math.atan2(long_v[1], long_v[0])) % 180.0
        h = parse_metres(tags.get("height"))
        if h is None:
            lv = tags.get("building:levels", "")
            h = float(lv) * LEVEL_H_M if re.fullmatch(r"\d+(\.\d+)?", lv or "") and float(lv) > 0 else DEFAULT_BUILDING_H_M
        rcx, rcy = rect.centroid.x, rect.centroid.y
        kind = "depot" if tags.get("building") in DEPOT_BUILDINGS else "building"
        b_candidates.append(
            {
                "id": f"bldg-{el['id']}",
                "kind": kind,
                "name": name_of({k: v for k, v in tags.items() if k in ("name", "name:en")}),
                "pos": {"x_mm": mm(rcx), "y_mm": mm(rcy)},
                "yaw_mdeg": int(round(yaw * 1000.0)) % 360_000,
                "shape": {
                    "type": "box",
                    "length_mm": min(max(mm(long_l), 3_000), 150_000),
                    "width_mm": min(max(mm(short_l), 2_500), 100_000),
                    "height_mm": quantise_mm(h, 2.5, 80.0),
                },
                "status": "intact",
                "_xy": (rcx, rcy),
                "_dims": (long_l, short_l, yaw),
            }
        )
    # Choose the (at most) ROUTE_MAX_M window of the chain that passes the most mapped towers of the
    # flight and the most buildings; then simplify and enforce the vertex spacing.
    pts_m = [node_xy[n] for n in best_route]
    full0 = LineString(pts_m)
    if full0.length > ROUTE_MAX_M:
        bx = np.array([b["_xy"][0] for b in b_candidates])
        by = np.array([b["_xy"][1] for b in b_candidates])
        best_w = None
        for start in np.arange(0.0, full0.length - ROUTE_MAX_M + 1e-6, 50.0):
            win = substring(full0, float(start), float(start) + ROUTE_MAX_M)
            near_t = sum(1 for t in air_towers if win.distance(Point(t["x"], t["y"])) <= 400.0)
            n_b = int(shapely.contains_xy(win.buffer(100.0), bx, by).sum()) if len(bx) else 0
            key = (min(near_t, 6), n_b, -float(start))
            if best_w is None or key > best_w[0]:
                best_w = (key, float(start), win)
        full = best_w[2]
        log(f"  route window starts {best_w[1]:.0f} m into the {full0.length:.0f} m chain ({best_w[0][0]} flight towers within 400 m, {best_w[0][1]} buildings within 100 m)")
    else:
        full = full0
    simp = list(LineString(list(full.simplify(SIMPLIFY_TOL_M, preserve_topology=False).coords)).coords)
    spaced = [simp[0]]
    for p in simp[1:-1]:
        if math.dist(p, spaced[-1]) >= MIN_VERTEX_SPACING_M:
            spaced.append(p)
    if math.dist(simp[-1], spaced[-1]) >= MIN_VERTEX_SPACING_M:
        spaced.append(simp[-1])
    elif len(spaced) > 1:
        spaced[-1] = simp[-1]
    # integer mm, no consecutive duplicates
    verts: list[tuple[int, int]] = []
    for x, y in spaced:
        p = (mm(x), mm(y))
        if not verts or p != verts[-1]:
            verts.append(p)
    # segments of at most SEGMENT_MAX_M: split edges at the limit
    out_v = [verts[0]]
    seg_first = [0]
    seg_acc = 0.0
    for a, b in zip(verts, verts[1:]):
        d = math.dist(a, b) / 1000.0
        while seg_acc + d > SEGMENT_MAX_M:
            f = (SEGMENT_MAX_M - seg_acc) / d
            cut = (a[0] + round((b[0] - a[0]) * f), a[1] + round((b[1] - a[1]) * f))
            if cut != out_v[-1] and cut != b:
                out_v.append(cut)
                seg_first.append(len(out_v) - 1)
                a = cut
                d = math.dist(a, b) / 1000.0
                seg_acc = 0.0
            else:
                break
        out_v.append(b)
        seg_acc += d
    seg_bounds = seg_first + [len(out_v) - 1]
    route_vertices = out_v
    route_line_m = LineString([(x / 1000.0, y / 1000.0) for x, y in route_vertices])
    route_len_m = sum(math.dist(a, b) for a, b in zip(route_vertices, route_vertices[1:])) / 1000.0
    segments = [
        {"id": f"seg-{k:03d}", "first_vertex": seg_bounds[k], "last_vertex": seg_bounds[k + 1]}
        for k in range(len(seg_bounds) - 1)
    ]
    for s in segments:
        sl = sum(math.dist(route_vertices[i], route_vertices[i + 1]) for i in range(s["first_vertex"], s["last_vertex"])) / 1000.0
        assert sl <= 1000.0, sl
    names = [road_names[n] for n in best_route if n in road_names]
    road_name = max(set(names), key=names.count) if names else ""
    route_name = f"{road_name} (OpenStreetMap road)" if road_name else "OpenStreetMap road"
    log(f"  route: {route_len_m:.0f} m, {len(route_vertices)} vertices, {len(segments)} segments, name '{road_name}'")

    # waypoint heights: ground + clearance, raised until every sampled point of every leg clears
    wp_xy = [(mm(t["x"]), mm(t["y"])) for t in air_towers]
    ground = [terrain.height_mm_at(x, y) for x, y in wp_xy]
    wp_z = [g + max(int(AIR_CLEARANCE_M * 1000), t["h_mm"] + 12_000) for g, t in zip(ground, air_towers)]
    wp_z = [int(math.ceil(z / 100.0)) * 100 for z in wp_z]
    required = int(AIR_REQUIRED_M * 1000)
    for _ in range(100):
        changed = False
        for k in range(len(wp_xy) - 1):
            (x0, y0), (x1, y1) = wp_xy[k], wp_xy[k + 1]
            length = math.hypot(x1 - x0, y1 - y0)
            steps = max(1, int(math.ceil(length / (AIR_SAMPLE_M * 1000.0))))
            worst = 0
            for s in range(steps + 1):
                f = s / steps
                z = wp_z[k] + (wp_z[k + 1] - wp_z[k]) * f
                g = terrain.height_mm_at(round(x0 + (x1 - x0) * f), round(y0 + (y1 - y0) * f))
                worst = max(worst, g + required - z)
            if worst > 0:
                bump = int(math.ceil(worst / 100.0)) * 100
                wp_z[k] += bump
                wp_z[k + 1] += bump
                changed = True
        if not changed:
            break
    else:
        raise SystemExit("could not lift the air path to the required clearance")

    # ---- stops on the route -----------------------------------------------------------
    cand = []  # (priority, chainage_m, dist_m, name, tower_osm_id or None)

    def project(x_m: float, y_m: float):
        pt = Point(x_m, y_m)
        return route_line_m.project(pt), pt.distance(route_line_m)

    for t in air_towers:
        c, dist_m = project(t["x"], t["y"])
        if dist_m <= 400.0:
            nm = name_of(t["tags"])
            cand.append((0, c, dist_m, f"Inspection point near tower {nm or t['id']}", t["id"]))
    for s in substations:
        c, dist_m = project(s["x"], s["y"])
        if dist_m <= 150.0:
            nm = name_of(s["tags"])
            cand.append((1, c, dist_m, f"Substation {nm}".strip() if nm else f"Substation {s['id']}", None))
    cand.sort(key=lambda t: (t[0], t[2], t[4] or 0, t[3]))
    chosen: list[tuple] = []
    for item in cand:
        c = item[1]
        if 5.0 <= c <= route_len_m - 5.0 and all(abs(c - o[1]) >= STOP_SPACING_M for o in chosen):
            chosen.append(item)
        if len(chosen) >= MAX_STOPS:
            break
    chosen.sort(key=lambda t: t[1])
    stops = []
    stop_for_tower: dict[int, str] = {}
    for k, (_, c, _, nm, tid) in enumerate(chosen, 1):
        sid = f"stop-{k:02d}"
        stops.append({"id": sid, "name": nm, "route_id": "main-road", "chainage_um": int(round(c * 1_000_000)), "dwell_ticks": STOP_DWELL_TICKS})
        if tid is not None:
            stop_for_tower[tid] = sid
    log(f"  stops on the route: {len(stops)} ({len(stop_for_tower)} also referenced by air-path waypoints)")

    waypoints = []
    for t, (x, y), z in zip(air_towers, wp_xy, wp_z):
        wp = {"pos": {"x_mm": x, "y_mm": y, "z_mm": z}, "dwell_ticks": 2}
        if t["id"] in stop_for_tower:
            wp["stop_id"] = stop_for_tower[t["id"]]
            wp["dwell_ticks"] = 3
        waypoints.append(wp)
    air_path = {"id": "power-line-flight", "name": "Power line inspection flight", "waypoints": waypoints, "closed": False}
    air_line_m = LineString([(w["pos"]["x_mm"] / 1000.0, w["pos"]["y_mm"] / 1000.0) for w in waypoints])
    air_len_m = air_line_m.length

    # building order: nearest the route and the flight line first
    focus = unary_union([route_line_m, air_line_m])
    for b in b_candidates:
        b["_d"] = focus.distance(Point(*b["_xy"]))
    total_footprints = len(b_candidates)
    b_candidates.sort(key=lambda b: (b["_d"], b["id"]))
    buildings = b_candidates[: args.max_buildings]
    log(f"  buildings: {total_footprints} usable footprints, {len(buildings)} kept (nearest the route/line); dropped: {dict(b_stats)}")

    # ---- entities ---------------------------------------------------------------------
    entities = []
    for t in sorted(towers.values(), key=lambda t: t["id"]):
        entities.append(
            {
                "id": f"tower-{t['id']}",
                "kind": "utility_tower",
                "name": name_of({k: v for k, v in t["tags"].items() if k in ("name", "ref")}),
                "pos": {"x_mm": mm(t["x"]), "y_mm": mm(t["y"])},
                "yaw_mdeg": 0,
                "shape": {"type": "mast", "height_mm": t["h_mm"], "radius_mm": TOWER_RADIUS_MM},
                "status": "standing",
            }
        )
    # poles: the ones nearest the focus line, at most MAX_POLES, none within 5 m of a tower
    tower_pts = MultiPoint([(t["x"], t["y"]) for t in towers.values()]) if towers else None
    pole_pool = []
    for p in kept_poles:
        if tower_pts is not None and Point(p["x"], p["y"]).distance(tower_pts) < 5.0:
            continue
        pole_pool.append((focus.distance(Point(p["x"], p["y"])), p["id"], p))
    pole_pool.sort(key=lambda t: (t[0], t[1]))
    poles_kept = [p for _, _, p in pole_pool[:MAX_POLES]]
    for p in poles_kept:
        h = parse_metres(p["tags"].get("height")) or POLE_DEFAULT_H_M
        entities.append(
            {
                "id": f"pole-{p['id']}",
                "kind": "utility_tower",
                "name": "",
                "pos": {"x_mm": mm(p["x"]), "y_mm": mm(p["y"])},
                "yaw_mdeg": 0,
                "shape": {"type": "mast", "height_mm": quantise_mm(h, 4.0, 30.0), "radius_mm": POLE_RADIUS_MM},
                "status": "standing",
            }
        )
    for b in buildings:
        entities.append({k: v for k, v in b.items() if not k.startswith("_")})
    entities.sort(key=lambda e: e["id"].encode())
    ids = [e["id"] for e in entities]
    assert len(ids) == len(set(ids)), "duplicate entity ids"

    # ---- landmarks --------------------------------------------------------------------
    jmax, imax = np.unravel_index(int(np.argmax(q)), q.shape)
    jmin, imin = np.unravel_index(int(np.argmin(q)), q.shape)
    landmarks = [
        {"id": "highest-point", "name": f"Highest point ({q[jmax, imax] / 10:.1f} m)",
         "sample": {"i": int(imax) + cx0 * CELLS_PER_SIDE, "j": int(jmax) + cy0 * CELLS_PER_SIDE}},
        {"id": "lowest-point", "name": f"Lowest point ({q[jmin, imin] / 10:.1f} m)",
         "sample": {"i": int(imin) + cx0 * CELLS_PER_SIDE, "j": int(jmin) + cy0 * CELLS_PER_SIDE}},
    ]
    centre = ((rx0 + rx1) / 2, (ry0 + ry1) / 2)
    place = None
    for el in osm["places"]["elements"]:
        tags = el.get("tags", {})
        nm = name_of({k: v for k, v in tags.items() if k in ("name:en", "name")})
        if not nm:
            continue
        x, y = (float(v) for v in frame.to_local(el["lon"], el["lat"]))
        if not inside(x, y):
            continue
        d = math.hypot(x - centre[0], y - centre[1])
        if place is None or (d, el["id"]) < (place[0], place[1]):
            place = (d, el["id"], nm, x, y)
    if place is not None:
        si = round(place[3] * 1000 / CELL_MM)
        sj = round(place[4] * 1000 / CELL_MM)
        landmarks.append({"id": "named-place", "name": place[2], "sample": {"i": si, "j": sj}})
    landmarks.sort(key=lambda l: l["id"])
    log(f"  landmarks: {[l['id'] for l in landmarks]}")

    # ---- write the pack (staging, then copy) -----------------------------------------
    world = {
        "routes": [{"id": "main-road", "name": route_name,
                    "vertices": [{"x_mm": x, "y_mm": y} for x, y in route_vertices], "segments": segments}],
        "air_paths": [air_path],
        "entities": entities,
        "stops": stops,
        "landmarks": landmarks,
        "closed_segments": [],
    }
    files: dict[str, bytes] = {"world.json": stable_json(world, indent=None)}
    chunk_ids = []
    for cx in range(cx0, cx1 + 1):
        for cy in range(cy0, cy1 + 1):
            j0 = (cy - cy0) * CELLS_PER_SIDE
            i0 = (cx - cx0) * CELLS_PER_SIDE
            block = q[j0 : j0 + CELLS_PER_SIDE + 1, i0 : i0 + CELLS_PER_SIDE + 1]
            files[f"terrain/c{cx:+05d}_{cy:+05d}.i16le"] = block.astype("<i2").tobytes()
            chunk_ids.append((cx, cy))
    chunk_ids.sort()

    attribution_text = build_attribution(
        pack_id, retrieved, osm_base, tile_info, frame, (cov_w, cov_s, cov_e, cov_n), (o_lon_e7, o_lat_e7)
    )
    files["ATTRIBUTION.md"] = attribution_text.encode("utf-8")

    assets = [{"path": p, "bytes": len(b), "sha256": hashlib.sha256(b).hexdigest()} for p, b in files.items()]
    assets.sort(key=lambda a: a["path"].encode())
    listing = "".join(f"{a['sha256']}  {a['path']}\n" for a in assets)
    content_hash = hashlib.sha256(listing.encode()).hexdigest()

    attribution_line = f"{DEM_CREDIT}.\n{DEM_NOTICE}.\n{OSM_CREDIT}"
    manifest = {
        "schema_version": 1,
        "pack_type": "exercise",
        "exercise_id": pack_id,
        "pack_version": retrieved.replace("-", "."),
        "title": args.title,
        "kind": "real_terrain",
        "description": (
            "Real terrain and real OpenStreetMap infrastructure for an area in Ukraine: Copernicus DEM GLO-30 "
            "elevation (a surface model that includes vegetation and buildings), mapped power towers and poles, "
            "building footprints (shown as oriented boxes) and one mapped road, with a power-line inspection "
            "flight and a road route. A civilian infrastructure-inspection exercise only. Results are indicative "
            "and not validated for operational planning."
        ),
        "frame": (
            "local metres: x east, y north, z up (heights above the EGM2008 geoid, 0.1 m steps). Local transverse "
            f"Mercator (PROJ: {frame.proj}) with its origin at lon {o_lon_e7 / 1e7:.7f}, lat {o_lat_e7 / 1e7:.7f} "
            "(WGS84 degrees) at local (0,0); sample (i,j) is at x = i*30 m, y = j*30 m; terrain heights are bilinear "
            "samples of GLO-30 at the sample's longitude/latitude."
        ),
        "chunk_spec": {
            "cells_per_side": CELLS_PER_SIDE,
            "cell_mm": CELL_MM,
            "z_quantum_mm": Z_QUANTUM_MM,
            "z_min_mm": Z_MIN_MM,
            "z_max_mm": Z_MAX_MM,
        },
        "chunks": [{"cx": cx, "cy": cy} for cx, cy in chunk_ids],
        "coordinate_precision_mm": 1,
        "route_length_tolerance_um": 1000,
        "generator": GENERATOR,
        "geo_source": {
            "west_e7": cov_w,
            "south_e7": cov_s,
            "east_e7": cov_e,
            "north_e7": cov_n,
            "origin_lon_e7": o_lon_e7,
            "origin_lat_e7": o_lat_e7,
            "elevation_source": (
                "Copernicus DEM GLO-30 (COP-DEM_GLO-30, 1 arc-second posts, about 30 m; digital surface model incl. "
                "vegetation and buildings; AWS Open Data bucket copernicus-dem-30m; tiles " + ", ".join(tile_names) + ")"
            ),
            "buildings_source": f"OpenStreetMap contributors, ODbL 1.0, extract retrieved {retrieved} (OSM data as of {osm_base})",
            "retrieved": retrieved,
            "attribution": attribution_line,
        },
        "assets": assets,
        "content_hash": content_hash,
    }
    files["manifest.json"] = stable_json(manifest, indent=2)

    stage = cache / "staging"
    if stage.exists():
        shutil.rmtree(stage)
    for p, b in files.items():
        dest = stage / p
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(b)
    if out_dir.exists():
        shutil.rmtree(out_dir)
    shutil.copytree(stage, out_dir)
    total_bytes = sum(len(b) for b in files.values())
    log(f"Pack written: {out_dir} ({len(files)} files, {total_bytes:,} bytes), content_hash {content_hash}")

    # ---- summary fixture ----------------------------------------------------------------
    n_towers = sum(1 for e in entities if e["id"].startswith("tower-"))
    n_poles = sum(1 for e in entities if e["id"].startswith("pole-"))
    n_bldg = sum(1 for e in entities if e["id"].startswith("bldg-"))
    summary = {
        "pack_id": pack_id,
        "title": args.title,
        "content_hash": content_hash,
        "pack_files": len(files),
        "pack_bytes": total_bytes,
        "bbox_e7": {"west": cov_w, "south": cov_s, "east": cov_e, "north": cov_n},
        "requested_bbox_deg": [west, south, east, north],
        "origin_e7": {"lon": o_lon_e7, "lat": o_lat_e7},
        "size_m": {"east": nx * CHUNK_MM // 1000, "north": ny * CHUNK_MM // 1000},
        "chunks": len(chunk_ids),
        "dem_tiles": tile_info,
        "dem_height_range_m": [qmin / 10, qmax / 10],
        "osm_retrieved": retrieved,
        "osm_data_timestamp": osm_base,
        "counts": {
            "towers": n_towers,
            "poles_in_area": len(poles_all),
            "poles_after_thinning": len(kept_poles),
            "poles_kept": n_poles,
            "buildings_usable_footprints": total_footprints,
            "buildings_kept": n_bldg,
            "depots": sum(1 for e in entities if e["kind"] == "depot"),
            "substations_in_area": len(substations),
            "entities": len(entities),
            "stops": len(stops),
            "landmarks": len(landmarks),
        },
        "route": {"id": "main-road", "length_m": round(route_len_m, 1), "segments": len(segments), "vertices": len(route_vertices)},
        "air_path": {
            "id": air_path["id"],
            "waypoints": len(waypoints),
            "waypoints_with_stop": len(stop_for_tower),
            "length_m": round(air_len_m, 1),
            "required_clearance_m": AIR_REQUIRED_M,
        },
        "excluded": {
            "rule": "military=*, landuse=military, building=bunker|military, and a "
            f"{MILITARY_BUFFER_M:.0f} m buffer round those features",
            "military_features_in_area": mil_features,
            "osm_ids_by_class": {k: sorted(v) for k, v in sorted(excluded.items())},
            "counts_by_class": {k: len(v) for k, v in sorted(excluded.items())},
        },
        "buildings_dropped": dict(sorted(b_stats.items())),
    }
    fixture_path.parent.mkdir(parents=True, exist_ok=True)
    fixture_path.write_bytes(stable_json(summary, indent=2))
    log(f"Summary written: {fixture_path}")

    # ---- preview ------------------------------------------------------------------------
    try:
        write_preview(
            cache / "preview.png", q, (rx0, ry0, rx1, ry1), road_geoms, line_geoms, buildings, towers, kept_poles,
            route_vertices, waypoints, stops, route_line_m,
        )
        log(f"Preview written: {cache / 'preview.png'}")
    except ImportError:
        log("Pillow not installed; preview skipped")


def build_attribution(pack_id, retrieved, osm_base, tiles, frame, cov, origin) -> str:
    cov_w, cov_s, cov_e, cov_n = cov
    tile_lines = "\n".join(f"  - `{t['name']}` ({t['bytes']:,} bytes, SHA-256 `{t['sha256']}`)" for t in tiles)
    return f"""# Attribution: exercise pack `{pack_id}`

Real terrain and real OpenStreetMap infrastructure for an area in Ukraine
({cov_w / 1e7:.5f}E to {cov_e / 1e7:.5f}E, {cov_s / 1e7:.5f}N to {cov_n / 1e7:.5f}N). Source data was
retrieved on {retrieved} and processed with `tools/area-prep/prepare_area.py`. The pack is a
derived, generalised product for a civilian infrastructure-inspection exercise. Results are
indicative and not validated for operational planning. Do not use it for navigation or engineering.

## 1. Elevation: Copernicus DEM GLO-30

- Product: Copernicus DEM GLO-30 (COP-DEM_GLO-30), called "Copernicus WorldDEM-30" in its licence.
  It is a **digital surface model**: heights include vegetation, buildings and other structures,
  not bare ground. Water bodies were flattened by the producer.
- Native sampling: 1 arc-second (about 30 m). Heights are metres above the EGM2008 geoid;
  horizontal datum WGS84.
- Source: Cloud Optimized GeoTIFF tiles in the AWS Open Data bucket `copernicus-dem-30m`,
  <https://registry.opendata.aws/copernicus-dem/>
{tile_lines}
- Licence: "Licence for Copernicus DEM instance COP-DEM-GLO-30-F Global 30m Full, Free & Open"
  (Licence for the use of the Copernicus WorldDEM-30), in
  <{DEM_LICENCE_URL}>. The wording of Articles 6(b) and 6(c) below was read from that PDF's
  COP-DEM-GLO-30-F text. That the bucket's data is distributed under the -F licence is taken
  from the bucket's registry page and was not otherwise verified.

Notice required by Article 6(b) for adapted or modified data (the heights here are resampled and
rounded to 0.1 m), quoted exactly:

> {DEM_CREDIT}

Sentence required by Article 6(c), quoted exactly:

> {DEM_NOTICE}

Under Article 6(e), anyone who redistributes this pack or its terrain files must keep both notices
and pass on the same obligations. Under Article 6(d), nothing here is endorsed by the data
provider, the licensor or any entity in charge of the Copernicus programme. Copernicus is a trade
mark owned by the European Union; WorldDEM is a trade mark owned by Airbus Defence and Space GmbH.

How the terrain was made: for each lattice sample (30 m spacing) the position in the local frame
was converted to longitude/latitude and the DEM was sampled bilinearly, then rounded to 0.1 m.

## 2. Infrastructure: OpenStreetMap

{OSM_CREDIT}. Data from <https://www.openstreetmap.org/copyright>, extracted on {retrieved} through
the Overpass API (OSM data as of {osm_base}), licensed under the Open Database Licence (ODbL) 1.0,
<https://opendatacommons.org/licenses/odbl/1-0/>.

Used: `power=tower`, `power=pole`, `power=line`, `power=substation`, `building=*` footprints,
`highway=trunk|primary|secondary|tertiary|unclassified|residential`, and `place=*` names.
Changes made: buildings are reduced to their minimum rotated rectangle with a height from the
`height` or `building:levels` tag (default 6 m); poles are thinned to one per 100 m; features are
clipped to the exercise area; operator tags are not copied. Features tagged `military=*`,
`landuse=military` or `building=bunker|military` (and anything within 150 m of them) are excluded.

The ODbL share-alike and attribution terms apply to the OpenStreetMap-derived content of
`world.json`. Whether the pack as a whole is a "Produced Work" or a "Derivative Database" has not
been assessed by the tool's author; the owner should confirm before publishing the pack.

## 3. Coordinate frame

Local transverse Mercator: `{frame.proj}`; origin at lon {origin[0] / 1e7:.7f}, lat {origin[1] / 1e7:.7f}
is local (0, 0); x east, y north, metres.
"""


# --------------------------------------------------------------------------------------
# Preview (QA only; not part of the pack)
# --------------------------------------------------------------------------------------


def write_preview(path, q, rect, road_geoms, line_geoms, buildings, towers, poles, route_vertices, waypoints, stops, route_line):
    from PIL import Image, ImageDraw

    rx0, ry0, rx1, ry1 = rect
    scale = 1.0 / 5.0  # px per metre => 5 m / px
    W = int(round((rx1 - rx0) * scale))
    H = int(round((ry1 - ry0) * scale))
    z = q.astype(np.float64) / 10.0
    # hillshade on the 30 m grid (north-up image)
    gy_, gx_ = np.gradient(z, 30.0)
    slope = np.arctan(np.hypot(gx_, gy_) * 1.0)
    aspect = np.arctan2(-gx_, gy_)
    az, alt = math.radians(315), math.radians(45)
    shade = np.sin(alt) * np.cos(slope) + np.cos(alt) * np.sin(slope) * np.cos(az - aspect)
    shade = np.clip(shade, 0, 1)
    zn = (z - z.min()) / max(1e-6, z.max() - z.min())
    base = np.stack([0.35 + 0.35 * zn, 0.55 + 0.25 * zn, 0.30 + 0.25 * zn], axis=-1) * (0.45 + 0.55 * shade[..., None])
    img = Image.fromarray((np.clip(base, 0, 1) * 255).astype(np.uint8)[::-1]).resize((W, H), Image.BILINEAR)
    d = ImageDraw.Draw(img)

    def px(x, y):
        return ((x - rx0) * scale, H - (y - ry0) * scale)

    for g in road_geoms:
        if len(g) >= 2:
            d.line([px(*p) for p in g], fill=(235, 235, 235), width=1)
    for b in buildings:
        long_l, short_l, yaw = b["_dims"]
        cx, cy = b["_xy"]
        a = math.radians(yaw)
        ux, uy = math.cos(a), math.sin(a)
        vx, vy = -uy, ux
        pts = [
            (cx + ux * s1 * long_l / 2 + vx * s2 * short_l / 2, cy + uy * s1 * long_l / 2 + vy * s2 * short_l / 2)
            for s1, s2 in ((-1, -1), (1, -1), (1, 1), (-1, 1))
        ]
        d.polygon([px(*p) for p in pts], fill=(150, 90, 60), outline=(90, 50, 30))
    for g in line_geoms:
        if len(g) >= 2:
            d.line([px(*p) for p in g], fill=(255, 140, 0), width=1)
    for p in poles:
        x, y = px(p["x"], p["y"])
        d.ellipse([x - 1, y - 1, x + 1, y + 1], fill=(120, 60, 160))
    for t in towers.values():
        x, y = px(t["x"], t["y"])
        d.ellipse([x - 3, y - 3, x + 3, y + 3], fill=(220, 20, 20), outline=(255, 255, 255))
    d.line([px(w["pos"]["x_mm"] / 1000.0, w["pos"]["y_mm"] / 1000.0) for w in waypoints], fill=(0, 220, 255), width=3)
    for w in waypoints:
        x, y = px(w["pos"]["x_mm"] / 1000.0, w["pos"]["y_mm"] / 1000.0)
        d.ellipse([x - 4, y - 4, x + 4, y + 4], outline=(0, 90, 160), width=2)
    d.line([px(x / 1000.0, y / 1000.0) for x, y in route_vertices], fill=(255, 230, 0), width=3)
    for s in stops:
        pt = route_line.interpolate(s["chainage_um"] / 1_000_000.0)
        x, y = px(pt.x, pt.y)
        d.rectangle([x - 4, y - 4, x + 4, y + 4], fill=(255, 255, 255), outline=(0, 0, 0))
    path.parent.mkdir(parents=True, exist_ok=True)
    img.save(path, optimize=False)


if __name__ == "__main__":
    main()
