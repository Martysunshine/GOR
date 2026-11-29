# gor-area

Builds a normal `real_terrain` exercise pack for any area of Ukraine: Copernicus DEM GLO-30 terrain and
OpenStreetMap power towers, poles, lines, substations, buildings and roads, 1:1 from the data, plus display-only map
layers (`layers.json`: land cover, water, the road, rail and river network, power lines and mapped trees). A separate
executable: the desktop app spawns `gor-area` and reads its progress lines. `gor-app`, `gor-cli` and `gor-ui`
must not depend on this crate (it is the only crate with network code: `ureq` + rustls, `tiff`; `flate2` reads the optional PBF extract).

Civilian infrastructure inspection only. Anything tagged `military=*`, `landuse=military`,
`building=bunker|military|barracks`, plus a 150 m buffer, is excluded (counts and OSM ids are in the summary).
Operator names are never copied. No RF content, no targeting, no ranking of sites.

## Commands

```
gor-area build --id <pack-id> --title "..." (--bbox W,S,E,N | --centre LAT,LON [--size-km N]) [--origin LON,LAT]
               [--out DIR] [--cache-dir DIR] [--offline] [--replace] [--max-buildings N] [--no-layers] [--surface-terrain]
               [--progress json|human] [--max-wall-minutes N] [--mirror URL]... [--watch-stdin] [--retrieved DATE]
               [--imagery [--max-cloud PCT] [--date-range START/END] [--scenes N]]
gor-area plan  (--bbox ... | --centre ... --size-km N) [--cache-dir DIR] [--json]     # no network
gor-area verify <pack-dir> [--progress json]
gor-area imagery --pack DIR [--cache-dir DIR] [--max-cloud 10] [--date-range START/END] [--scenes 5] [--gsd-m 5]
                 [--summary FILE] [--offline] [--retrieved DATE] [--stac-url URL] [--progress json] [--max-wall-minutes N]
gor-area imagery --pack DIR --file GEOTIFF --attribution "TEXT" [--gsd-m M] [--acquired DATE] [--summary FILE]
```

Exit codes: 0 ok, 1 failure (message names the step and a remedy), 2 usage (bad arguments, area outside Ukraine's
box 22.0-40.5 E / 44.0-52.6 N, size outside 1-12 km per side). Defaults: size 6 km, `--out ./<id>`,
`--cache-dir ./gor-area-cache/<id>`, no building cap (every usable footprint; `--max-buildings N` is an optional
ceiling), map layers on (`--no-layers` skips the four layer classes and `layers.json`), `--max-wall-minutes 15`.

Output: the pack folder (`manifest.json`, `world.json`, `terrain/*.i16le`, `layers.json`, `ATTRIBUTION.md`; accepted by
`gor_exercise::ExercisePack::open/verify/load_world`) and **`<out>/../<id>.summary.json`** next to it (not inside the
pack, so the pack stays exactly its manifest assets). The pack is written to a hidden sibling folder, verified with the
exercise loader, then renamed; an existing pack is never touched unless `--replace` (the old one is moved aside and
restored if the swap fails). Same cache gives byte-identical output (sorted keys, the only date is the retrieval date
stored in `cache/retrieved.json`).

## Satellite imagery (`imagery`, `build --imagery`)

Adds (or replaces) `imagery.png` (8-bit RGB, north row first) and `imagery.json` (`gor_core::imagery::ImageryInfo`:
bounds, size, source, scene id, date, cloud cover, pixel size) in an existing real-terrain pack. Display only: the
loader attaches it as `World::imagery`, outside `WorldData` and the state hash.

### Sentinel-2 composite (default)

* Search: one POST to the Element 84 Earth Search STAC API (`https://earth-search.aws.element84.com/v1/search`,
  collection `sentinel-2-l2a`, the field's box, `--date-range` (default the last two years), least cloudy first,
  100 items). No credentials; user agent `gor-area/<version>`.
* Choice: among items whose valid-data footprint holds the whole field and whose scene cloud cover is at most
  `--max-cloud` (default 10 %), the growing-season (May to September) ones (all if there is none), grouped by MGRS
  tile, relative orbit (same pixel grid and viewing geometry) and season (one year: fields change crop between years,
  and a per-band median across years mixes them into colours no scene shows); the group with the most scenes (ties:
  the newest), and from it the `--scenes` (default 5) least cloudy. None found, none holding the field, or all too cloudy is an error naming the
  least cloudy candidate and the remedy.
* Bands: the 10 m surface-reflectance COGs B04, B03, B02 (assets `red`, `green`, `blue`, uint16) and the 20 m scene
  classification (`scl`), not the 8-bit TCI. Reflectance = DN x scale + offset from the item's `raster:bands`; the
  offset is 0 when Earth Search reports `earthsearch:boa_offset_applied: true` (the L2A -1000 DN offset is already in
  the DNs; the summary records each scene's offset and 1st-percentile red DN as a check).
* Reading: each file's header (one 64 KiB range) and only the tiles under the field (range requests, neighbours
  merged), retried like the DEM download. Projection from the item's `proj:epsg` (checked against the GeoKeys).
* Composite: per 10 m pixel and band, the median of the scenes whose SCL class is 4-7 (vegetation, not vegetated,
  water, unclassified); classes 1 (saturated), 2 (dark area / shadow), 3 (cloud shadow), 8-9 (cloud), 10 (cirrus) and
  11 (snow) are left out. A pixel clear in no scene takes the median of every scene (counted in the summary). With
  fewer than 2 scenes the single best scene is shown.
* Grid: every output pixel is mapped local frame -> lon/lat -> the tile's UTM zone and interpolated with Lanczos-3
  (bilinear next to missing data) at `--gsd-m` (default 5 m). That grid is resampled from 10 m data for display and
  holds no finer detail; the meta and attribution say so. If the PNG would pass 4 MB the grid is made coarser in
  0.25 m steps (noted; the summary records the size asked for). The 7.7-9.6 km Kharkiv
  fields land at 5.75-7.25 m (urban texture compresses worse than farmland).
* Colour (constants in `raster.rs`): one linear stretch for all three bands from the 1st to the 99th percentile of the
  field's red, green and blue reflectances together (keeps the colour balance), gamma 1/1.25, saturation x1.15 about
  the Rec. 709 luma, then an unsharp mask on the luma (Gaussian sigma 1 output pixel, amount 0.5). Global tone curves
  and an edge filter only; nothing is painted in.
* `imagery.json`: `source` names the method and every scene id; `scene_id` is `median of N: <ids>` (or the one id);
  `acquired` is the newest scene's date; `cloud_cover_pct` the highest reported scene cover; `gsd_mm` the output
  pixel.
* Pack update: the pack is verified first, then rewritten through a verified staging folder: manifest assets and
  `content_hash`, a sentence in the description, `Contains modified Copernicus Sentinel data <years>` in
  `geo_source.attribution`, a section 4 in `ATTRIBUTION.md` (scenes, dates, cloud cover, source URLs, method and
  constants); the summary (`--summary FILE`, else `<pack parent>/<id>.summary.json` if it exists) gets an `imagery`
  block and the new `content_hash`. Re-running replaces, never repeats.
* Cache: `imagery/stac/<hash>.json` (the search) and `imagery/cog/<scene>/<red|green|blue|scl>/o<start>_n<len>.bin`
  (the byte ranges); a second run, or `--offline`, makes no request. Cache kind `imagery` in `cache status|clear`.
* Progress steps `imagery-search`, `imagery-read`, `imagery-composite`, `imagery-resample`, `write`, `verify`; the
  closing line carries the `imagery` summary block.

### User-supplied imagery (`--file`)

A drone orthophoto or imagery you are licensed to use: any north-up 8-bit RGB or RGBA GeoTIFF (DEFLATE, LZW or
uncompressed) in a WGS84 UTM zone (EPSG:32601-32660, 32701-32760), WGS84 longitude/latitude (4326) or Web Mercator
(3857). No network. `--attribution "TEXT"` is required: it goes into `imagery.json`'s `source` (which starts with
`User-supplied imagery, not Copernicus data:`), section 4 of `ATTRIBUTION.md`, an `Imagery: TEXT` line of
`geo_source.attribution` (replacing the Copernicus notice) and the summary. `--acquired DATE` gives the capture date
(default the file's TIFF `DateTime` tag; neither is a usage error).

* Grid: the part of the terrain rectangle the file overlaps, snapped to the output grid, at `--gsd-m` (default the
  file's own pixel size on the ground; never finer than 0.25 m; coarsened until it fits 4096 x 4096 px, with a note).
* Resampling: a file much finer than the output is first averaged over whole k x k blocks, then every output pixel
  is mapped local frame -> lon/lat -> the file's CRS and sampled bilinearly. Colours are kept as supplied; alpha 0 or
  the `GDAL_NODATA` colour is no data (black).
* Errors with a remedy: another CRS (`gdalwarp -t_srs EPSG:326zz ...`), a rotated or ungeoreferenced file, a file that
  does not overlap the field (both extents given), a non-RGB file.

## Progress protocol (`--progress json`)

stdout carries only JSON objects, one per line; human text goes to stderr. Keys are alphabetical (JSON is unordered).

```
{"step":"dem","detail":"tile N50E029","done":1,"total":1}
```

`step` is one of `plan`, `dem`, `osm-power` (towers, poles, lines, substations), `osm-buildings`, `osm-roads` (roads,
places, military and the map-layer classes landcover, streets, rail_water, trees), `build-terrain`, `build-world`, `write`, `verify`; every such line has string `detail` and integer
`done` <= `total`. Closing line, exactly one:

* `{"step":"done","detail":"<pack dir>","done":1,"total":1,"pack":..,"summary":..,"content_hash":..,"has_route":bool,"has_air_path":bool,"downloaded_bytes":n,"requests":n,"retries":n,"mirrors":{class:mirror}}`
* `{"step":"error","failed_step":"<step>","message":"..","remedy":".."}`

Cancellation: create a file named `cancel` in the cache folder, or (with `--watch-stdin`) close the tool's stdin.
The tool stops at the next step or request, removes its staging folder, writes no pack and exits 1 with an `error`
line whose message is `cancelled`; the cache is kept for the next run.

## Network behaviour

* DEM: `https://copernicus-dem-30m.s3.amazonaws.com/<tile>/<tile>.tif` (credential free), whole tiles, 1 to 4 per area,
  mosaicked across 1 degree boundaries (neighbouring posts are fetched from the neighbouring tile). GLO-30 files are
  PixelIsPoint with 1.5" longitude posts at 50 N; the reader handles both conventions. A 404 means an all-sea tile.
* OSM: one combined query per class with `[timeout:90]`, POSTed to mirrors in rotation
  (`overpass-api.de`, `overpass.kumi.systems`, `overpass.private.coffee`, `z.overpass-api.de`), a per-request timeout
  (120 s), 1 s between mirrors and exponential back-off with jitter (4 s x 2^round, capped 90 s) after a full round,
  `Retry-After` honoured on 429, 504 / 5xx / `runtime error` / "timed out" bodies / non-JSON bodies retried, 400 fatal.
  Each class is cached on success (`osm/<class>.json`); a run resumes from the cache. Boxes over 40 km2 (buildings,
  roads: 3 km tiles) or 150 km2 (other classes: 6 km tiles) are split and merged by OSM id, each part cached under
  `osm/parts/`; a region the server keeps timing out on is split in quarters (twice). Total network wall time is
  limited (default 15 min) with a clear final error. User agent `gor-area/<version>`, nothing personal.
* `--offline` uses only the cache and fails naming the missing tile or class.

## OSM sources: live Overpass (default) and an optional offline extract

`--source auto|overpass|extract` on `build` and `viewport` (default `auto`).

| | live Overpass | offline extract (optional) |
|---|---|---|
| data | live, tiny per-tile requests, cached | a day-old Geofabrik snapshot, indexed once |
| disk | nothing up front, then the capped cache (below) | the national file is ~0.9 GB (Ukraine: Geofabrik has no smaller extract inside the country), index ~0.3-0.5 GB, temporary work space during indexing ~3x the file |
| network | needs a working Overpass mirror | none after the one-time download |
| when | always the first choice | when Overpass is unusable (the 502/504 days) or the machine must work offline |

* `auto` = live Overpass first (mirrors, back-off, 3 km tiles); **only if Overpass fails** and a registered extract
  index **covers the whole area** (PBF header box, else the extent of the indexed tiles) the extract answers, with a
  note on stderr. After one Overpass failure the rest of the run does not wait for Overpass again. Without an index
  `auto` is exactly the old behaviour.
* `extract` = never ask Overpass (an error if there is no usable index); `overpass` = never use the extract.
* The extract is looked up in `--extract-dir DIR` (the `--cache-dir` given to `extract index`), else env
  `GOR_EXTRACT_DIR`, else the run's `--cache-dir`. The app should pass an **absolute** `--extract-dir`.
* Same structure from either source: the index stores the elements the Overpass classes select (towers, poles, lines,
  substations, buildings incl. multipolygons, roads, places, military, water) and serves them in the Overpass JSON
  shape, so the military exclusion, the building cap/ordering and the viewport JSON are the same code. The viewport
  JSON gains `source` (`kind`: overpass|extract|mixed, and for the extract its timestamp and the Geofabrik
  attribution); `osm_timestamp` is the extract's replication timestamp. A pack built from the extract has
  `osm_source: "extract"` in its summary and `Extract: Geofabrik GmbH, <date>` in `ATTRIBUTION.md` and the manifest.
* Not from the extract: DEM tiles (still the Copernicus bucket), and tags outside the whitelist (no operator, no
  addresses).

```
gor-area extract download [--dest DIR] [--region europe/ukraine | --url URL] [--yes] [--progress json]
gor-area extract download --file PATH [--dest DIR]        # register a PBF you already have; no network
gor-area extract index --pbf FILE --cache-dir DIR [--progress json]
gor-area extract info --cache-dir DIR
```

`download` first shows the size (HEAD) and **does nothing without `--yes`** (exit 2, message with the MB). It then
fetches the published `.md5`, refuses if there is none, checks free space (>= 3x the file on the destination drive),
downloads in 64 MiB `Range` requests appended to `<name>.part` (an interrupted run, or a later run, continues where
the file ends; a different server version restarts), verifies size and MD5 (a mismatch deletes the partial file),
renames atomically and records `extract-source.json` (size, md5, "OSM data as of" from the header's
`osmosis_replication_timestamp`). Progress: `{"step":"extract-download","detail":..,"done":bytes,"total":bytes}`.
User agent `gor-area/<version>`. Keep the file outside the repository.

`index` makes four streaming passes (backwards through relations and ways, forwards through nodes with a merge
against the sorted needed node ids, way resolution against an on-disk node store, then per-tile sort), RAM bounded by
`--spill-nodes` (8 bytes per id, default 16 M = 128 MB) plus a 64 MB node block cache. Output
`<cache-dir>/extract/tiles/<ix>/<iy><b|r|o>.gax` (0.05 degree tiles: buildings, roads, other; zlib) and
`manifest.json` last (a half-written index is never used); same input gives byte-identical output.

## Cache (dem, osm, viewport, extract)

* Cap `--cache-max-mb` (default 2048, 0 = unlimited) over the evictable kinds `dem/*.tif`, `osm/**.json`,
  `viewport/t<ix>_<iy>.json`. Every use refreshes a file's modification time; at the end of a build, viewport or
  hillshade run the **least recently used tiles** are deleted until the total fits. Never evicted: tiles this run
  used (a build's own DEM tiles and OSM classes), anything used in the last 10 minutes (another process's open build),
  and the extract (counted, never evicted automatically).
* `gor-area cache status --cache-dir DIR [--json]`: files/tiles, bytes, oldest and newest use per kind.
  `gor-area cache clear --cache-dir DIR [--kind dem|osm|viewport|imagery|extract] [--older-than-days N]`.
* Progress and results report hits vs downloads: viewport events say `tile 604_1004 (cache|downloaded|extract)`, the
  closing line has `cache: {hits, downloads, extract_tiles, evicted_files, evicted_bytes}`; the build's closing
  line has `cache_hits`, `cache_downloads`, `cache_evicted_*` and `osm_source`.

Disk use (live source). A typical 5 km field (the Fastiv pack's cache): one GLO-30 DEM tile 29 MB (1 to 4 tiles per area,
so 29 to 116 MB) + OSM classes 2.2 MB = about 31 MB, up to about 120 MB; a pack itself is a few MB. Browsing: a viewport
tile (0.05 degree, about 5.5 x 3.6 km) caches roughly 1 to 2 MB of JSON in the countryside and several MB in a large
town, so 50 viewports that touch about 50 distinct tiles take about 50 to 100 MB (a few hundred MB in cities), plus
the DEM tiles of any hillshade; the 2048 MB default cap holds all of that and evicts the least recently used tiles
beyond it. (The viewport figures are estimates from the Fastiv OSM cache: Overpass could not be reached when this was
written.)

## Data handling

Local frame: transverse Mercator on WGS84 (`+proj=tmerc +lat_0 +lon_0 +k=1`, origin = south-west corner rounded to 1e-7
degree), own Krüger n-series to order 6 (`proj.rs`; tests against PROJ values to 1 mm and a 12 km round trip below
1 cm). Terrain: 30 m lattice, 64-cell chunks, 0.1 m heights, shared edges identical. Entities as the Python tool:
`tower-<id>` masts, `pole-<id>` (thinned to one per 100 m, except poles of a `minor_line` with fewer than 5 poles in
the area, which are all kept; at most 300, nearest the route/line), `bldg-<id>` oriented boxes (minimum-area rotated
rectangle; footprints 12-2000 m2; height from `height` (mapped), else `building:levels` x 3 m (+ `roof:height`, or
`roof:levels` x 1.5 m) (levels), else an estimate from the GLO-30 surface model (dsm_estimate: 90th percentile of the
surface inside the footprint minus the 10th percentile on rings 15-60 m beyond it, slope removed; footprints >= 150 m2,
estimates 3-150 m, clamped to 120 m), else the class default (3 m garages/sheds/kiosks, 6 m otherwise); stored 2.5-120 m;
`industrial|warehouse|service` become depots), `bldg-r<id>[-k]` for
`type=multipolygon` relations (outer rings joined; holes ignored), `sub-<n|w|r><id>` depot boxes (20 x 12 x 6 m, fixed
size, at the mapped centre) for `power=substation` (at most 200). No building cap by default; `--max-buildings N` keeps
the N footprints nearest the route / flight line (or the area centre if neither), ties by id. The summary reports
`buildings_cap` and `buildings_height` (`height_source` counts and the rule).

* **Bare-earth terrain**: GLO-30 is a surface model, so before the lattice is quantised every sample inside or within
  30 m of a usable building footprint and inside a forest, park or orchard polygon of the map layers (plus one sample)
  is replaced by a harmonic (Laplace) fill from the open ground around it (SOR to 1 mm, never above the surface);
  open ground, roads, rail and water are unchanged. Entities stand on the corrected ground, building heights are
  surface minus corrected ground, the air path's clearance is still measured over the surface. Summary:
  `terrain_correction` (`rule`, `footprints_flattened`, `polygons_flattened`, `samples_changed`, `max_change_m`).
  `--surface-terrain` keeps the raw surface model (the Python-equivalence test uses it).
* **Map layers** (`layers.json`, `gor_core::layers::MapLayers`, canonical JSON, integer mm, listed in the manifest
  with its SHA-256): land cover from the `landcover` class (`landuse`, `natural`, `leisure`, `water=*`,
  `waterway=riverbank`; ways and multipolygon relations with holes; fetched without a global bbox so whole outlines
  come back and are clipped exactly), lines from `roads`, `streets` (every other highway incl. paths), `rail_water`
  and `lines` (power), trees from `trees` (`natural=tree`). Projected with the pack frame, clipped to the field,
  Douglas-Peucker 0.5 m (1.5 m for paths and tracks), sorted by id; tunnels and culverts left out; widths from
  `width`, else `lanes` x 3.5 m, else a class default. Military features and their 150 m buffer are excluded (areas by
  the centroid of the clipped outline, lines cut, trees by position; ids under `excluded.osm_ids_by_class` as
  `layer_areas`, `layer_lines`, `trees`). The summary has `layers` (per-class counts, km of line per class, dropped
  counts, tolerances, rule) and `layers_bytes`. The extract index (version 2) serves the same classes; a version-1
  index still serves everything else and names the re-index remedy for the layer classes.

* **Route**: longest connected chain of `highway=trunk..residential` (double-sweep shortest path); best 8 km window
  (most flight towers within 400 m, then buildings within 100 m), simplified at 1 m, vertices >= 5 m apart, segments
  <= 990 m. Needs a chain of at least 1 km; otherwise the pack has **no route and no stops** (the world still loads).
* **Air path**: the one real `power=line` way with the most mapped towers in a contiguous run inside the area (ways
  are not merged), at least 3 towers; waypoints at ground + 45 m (or tower height + 12 m), raised until every point
  sampled every 8 m is >= 42 m above the stored terrain. No such line: **no air path** (the app falls back to a
  stationary preview and Run setup offers waypoint placement).
* **Stops**: inspection points at flight towers within 400 m of the road, then substations within 150 m, >= 150 m apart,
  at most 12.

## Equivalence with the committed Python pack (`ukraine-fastiv-power`)

`tests/equivalence.rs` builds the Fastiv bbox offline from `tools/area-prep/cache/ukraine-fastiv-power` and compares
with `assets/exercises/ukraine-fastiv-power` (skipped with a message if the git-ignored cache is absent):

| | Python | Rust |
|---|---|---|
| chunks, `chunk_spec` | 9, same | 9, same |
| towers | 107 | 107 (all positions identical to the millimetre) |
| buildings | 2154 | 2154 (2133 identical; 21 differ by < 0.5 m or < 1.3 degrees yaw, 2 by a roof tag height) |
| terrain samples | 38025 | 38025 byte-identical (0 quanta difference) |
| route | 7999 m, 9 segments, 83 vertices | identical vertices |
| air path | way 364533587, 20 waypoints | identical waypoints; min clearance 44.7 m (>= 40 m at 16 m sampling) |
| stops, landmarks | 9, 3 | identical |
| poles | 96 | 121 (the short-line exemption keeps 25 more) |
| other entities | | +44 `sub-*` substation depots (the Python tool only used substations for stops) |

Differences, honestly: near-ties in the minimum rotated rectangle resolve differently from GEOS in 19 buildings;
`roof:*` tags (a requirement of this tool) change 2 heights; the pole exemption and substation depots are new.
Multipolygon buildings and the `barracks` exclusion do not show here because the cached Overpass answers predate them
(they are covered by the synthetic pipeline tests). The summary and pack `content_hash` differ from the Python pack's
because `generator` and the pole/substation entities differ.

## Limits

GLO-30 is a surface model (trees and buildings included, 30 m posts). Buildings are boxes; multipolygon holes and
`building:part` are ignored. Power lines are not joined across ways. OSM positions are as mapped. Indicative only,
not for navigation or engineering. ODbL share-alike applies to the OSM-derived content; the owner should confirm the
Produced Work question before publishing a pack.
