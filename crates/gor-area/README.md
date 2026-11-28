# gor-area

Builds a normal `real_terrain` exercise pack for any area of Ukraine: Copernicus DEM GLO-30 terrain and
OpenStreetMap power towers, poles, lines, substations, buildings and roads, 1:1 from the data. A separate
executable: the desktop app spawns `gor-area` and reads its progress lines. `gor-app`, `gor-cli` and `gor-ui`
must not depend on this crate (it is the only crate with network code: `ureq` + rustls, `tiff`).

Civilian infrastructure inspection only. Anything tagged `military=*`, `landuse=military`,
`building=bunker|military|barracks`, plus a 150 m buffer, is excluded (counts and OSM ids are in the summary).
Operator names are never copied. No RF content, no targeting, no ranking of sites.

## Commands

```
gor-area build --id <pack-id> --title "..." (--bbox W,S,E,N | --centre LAT,LON [--size-km N]) [--origin LON,LAT]
               [--out DIR] [--cache-dir DIR] [--offline] [--replace] [--max-buildings N]
               [--progress json|human] [--max-wall-minutes N] [--mirror URL]... [--watch-stdin] [--retrieved DATE]
gor-area plan  (--bbox ... | --centre ... --size-km N) [--cache-dir DIR] [--json]     # no network
gor-area verify <pack-dir> [--progress json]
```

Exit codes: 0 ok, 1 failure (message names the step and a remedy), 2 usage (bad arguments, area outside Ukraine's
box 22.0-40.5 E / 44.0-52.6 N, size outside 1-12 km per side). Defaults: size 6 km, `--out ./<id>`,
`--cache-dir ./gor-area-cache/<id>`, `--max-buildings 4000`, `--max-wall-minutes 15`.

Output: the pack folder (`manifest.json`, `world.json`, `terrain/*.i16le`, `ATTRIBUTION.md`; accepted by
`gor_exercise::ExercisePack::open/verify/load_world`) and **`<out>/../<id>.summary.json`** next to it (not inside the
pack, so the pack stays exactly its manifest assets). The pack is written to a hidden sibling folder, verified with the
exercise loader, then renamed; an existing pack is never touched unless `--replace` (the old one is moved aside and
restored if the swap fails). Same cache gives byte-identical output (sorted keys, the only date is the retrieval date
stored in `cache/retrieved.json`).

## Progress protocol (`--progress json`)

stdout carries only JSON objects, one per line; human text goes to stderr. Keys are alphabetical (JSON is unordered).

```
{"step":"dem","detail":"tile N50E029","done":1,"total":1}
```

`step` is one of `plan`, `dem`, `osm-power` (towers, poles, lines, substations), `osm-buildings`, `osm-roads` (roads,
places, military), `build-terrain`, `build-world`, `write`, `verify`; every such line has string `detail` and integer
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

## Data handling

Local frame: transverse Mercator on WGS84 (`+proj=tmerc +lat_0 +lon_0 +k=1`, origin = south-west corner rounded to 1e-7
degree), own Krüger n-series to order 6 (`proj.rs`; tests against PROJ values to 1 mm and a 12 km round trip below
1 cm). Terrain: 30 m lattice, 64-cell chunks, 0.1 m heights, shared edges identical. Entities as the Python tool:
`tower-<id>` masts, `pole-<id>` (thinned to one per 100 m, except poles of a `minor_line` with fewer than 5 poles in
the area, which are all kept; at most 300, nearest the route/line), `bldg-<id>` oriented boxes (minimum-area rotated
rectangle; footprints 12-2000 m2; height from `height`, else `building:levels` x 3 m (+ `roof:height`, or
`roof:levels` x 1.5 m), else 6 m; `industrial|warehouse|service` become depots), `bldg-r<id>[-k]` for
`type=multipolygon` relations (outer rings joined; holes ignored), `sub-<n|w|r><id>` depot boxes (20 x 12 x 6 m, fixed
size, at the mapped centre) for `power=substation` (at most 200). Cap: `--max-buildings` keeps the footprints nearest
the route / flight line (or the area centre if neither), ties by id; the summary reports `buildings_cap`.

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
