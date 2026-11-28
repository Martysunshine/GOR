# area-prep: real-terrain exercise packs for areas of Ukraine

`prepare_area.py` builds an exercise pack of `kind: real_terrain` (real Copernicus GLO-30
relief plus real OpenStreetMap power towers, buildings and one road) that `gor_exercise::ExercisePack`
opens, verifies and loads like the authored Ridge Road pack. It is a one-time data job (decision
D-22): `gor.exe` stays network-free, only this tool touches the network, and only to fill
`tools/area-prep/cache/<id>/` (git-ignored). With a complete cache a re-run needs no network and
writes byte-identical files (`--offline` enforces that).

Scope: civilian infrastructure inspection only (a drone inspects power towers, a rover drives a
road). Anything tagged `military=*`, `landuse=military`, `building=bunker|military`, and anything within
150 m of such a feature, is dropped. Operator tags are never copied. No RF modelling.

## Setup

```
C:\Python313\python.exe -m venv tools\area-prep\.venv
tools\area-prep\.venv\Scripts\python -m pip install -r tools\area-prep\requirements.txt
```

`rasterio`, `numpy`, `shapely` are the versions pinned by `tools/atlas-prep`; `pyproj` does the local
projection; `pillow` only draws the preview PNG.

## The sample pack and the exact command

Pack `ukraine-fastiv-power`: the town of Fastiv (Kyiv oblast, 50.08 N, 29.92 E), 5.76 x 5.76 km.

Why here: central Ukraine, far from the front line, no military site in the area (OSM has one
tagged feature in the box, which the exclusion rule removed together with 26 buildings and one
substation within its 150 m buffer). A town centre (2,154 usable building footprints), a mapped
35 kV power line with 20 towers in a row plus 87 more mapped towers (110 kV lines, substation
yards), a connected 11 km road network, and 84 m of relief (148 to 232 m) around a river valley.
A density scan with Overpass picked it from Fastiv, Bila Tserkva and Khmelnytskyi (about 120 to
135 `power=tower` nodes per 6 km box each, Fastiv with a far smaller building count, so a smaller pack).

```
tools\area-prep\.venv\Scripts\python -I tools\area-prep\prepare_area.py ^
    --id ukraine-fastiv-power ^
    --title "Fastiv power line (Ukraine, real terrain)" ^
    --bbox 29.877,50.052,29.9565,50.1035
```

(first run: 8 Overpass requests over more than an hour because `overpass-api.de` was returning 502s;
the tool retries with exponential backoff and caches every class as soon as it succeeds.)
Cache date and Overpass timestamp: retrieved 2026-11-28, OSM data as of 2026-11-28T19:30:33Z.
Outputs: `assets/exercises/ukraine-fastiv-power/` (12 files), `fixtures/real-terrain/<id>.summary.json`,
`tools/area-prep/cache/<id>/preview.png`.

## Using another area

1. Pick a box in Ukraine (the pack id must be a valid ID: lowercase, `[a-z0-9._-]`, at most 64 characters).
   A 5.76 km square is exactly 3 x 3 chunks of 1.92 km; any box is grown to whole chunks from the
   origin, and the manifest records the box that is actually covered.
2. Check the area has enough mapped infrastructure first: a `power=line` way with at least 8 mapped
   `power=tower` nodes inside the box, and a connected road chain of at least 4 km. The tool stops with a
   message if not.
3. Run the command above with your `--id`, `--title`, `--bbox W,S,E,N` (and optionally `--origin lon,lat`,
   default the south-west corner). A box that crosses a 1-degree DEM tile boundary downloads both tiles and
   mosaics them at 1 arc-second (that path is implemented but was not exercised here).
4. Look at `cache/<id>/preview.png`, then add a test like `crates/gor-exercise/tests/real_terrain_pack.rs`.

## What the tool does

* **Frame.** Local transverse Mercator, `+proj=tmerc +lat_0=<olat> +lon_0=<olon> +k=1 +x_0=0 +y_0=0
  +ellps=WGS84 +units=m`, origin rounded to 1e-7 degree (so the manifest rebuilds it exactly), at local
  (0, 0). x east, y north, z up. Grid north differs from true north by at most about 0.07 degree across
  the area; all layers share the frame, so they stay registered with each other. The manifest `frame`
  string and `geo_source` carry the origin and box.
* **Terrain.** Lattice sample `(i, j)` is at x = i x 30 m, y = j x 30 m; its longitude/latitude comes from
  the inverse transform and the height is a bilinear sample of GLO-30, rounded to 0.1 m
  (`cell_mm 30000`, `cells_per_side 64`, `z_quantum_mm 100`, `z_min -100 m`, `z_max 3000 m`). Chunks
  `terrain/c+XXXX_+YYYY.i16le` are cut from one array, so shared edge samples are identical.
* **Towers and poles.** `power=tower` nodes become `utility_tower` entities `tower-<osm id>`, a `Mast`
  of the `height` tag (default 30 m, 8 to 120 m, 0.1 m steps) and 0.4 m radius; the name is `name:en`,
  `name` or `ref`. `power=pole` nodes are thinned greedily to one per 100 m, the 300 nearest the route and
  the flight line are kept (`pole-<osm id>`, 9 m, 0.15 m radius). Here: 107 towers, 236 poles thinned to 96.
* **Buildings.** Closed `building=*` ways become the minimum rotated rectangle `Box` (length along the long
  side, `yaw_mdeg` integer, `building:levels` x 3 m or the `height` tag, default 6 m). Footprints under 12 m2 or
  over 2,000 m2 are skipped; at most 2,500, nearest the route and the flight line first.
  `building=industrial|warehouse|service` become `depot`. IDs `bldg-<osm id>`. Here: 2,154 (99 depots).
* **Route.** The graph of `highway=trunk|primary|secondary|tertiary|unclassified|residential` ways inside the
  box; the longest connected chain (double-sweep shortest paths, so spurs are dropped) of 11.5 km; the
  8 km window that passes most flight towers and most buildings is kept (starts 1.45 km in); simplified at 1 m,
  vertices at least 5 m apart, integer mm, edges split so every segment is at most 990 m
  (`seg-000` ...). Here: 8.0 km, 9 segments, 83 vertices. Stops are `stop-NN`, chosen greedily at least 150 m
  apart from towers on the flight and substations within 150 m of the road: 9 stops.
* **Air path.** One real OSM `power=line` way (the one with most mapped towers in a contiguous run inside the
  box; ways are not merged): open path through its towers, 20 waypoints, 2.24 km, each waypoint above its tower
  at ground + 45 m (or tower height + 12 m if higher), raised until every point sampled every 8 m along every leg is
  at least 42 m above the stored terrain (the pack test requires 40 m, sampled every 16 m).
  **Stops are route stops** in the contract (`Stop` needs a `route_id` and a chainage), so a waypoint can only
  reference a stop on the road: where a flight tower is within 400 m of the road, the stop at the nearest road
  point carries its name and the waypoint carries that `stop_id` (here 1 of 20 waypoints, because the line runs
  1 to 2 km from the road); every other waypoint dwells 2 ticks without a stop. Both vehicles can still be run
  together on the same pack.
* **Landmarks.** `highest-point`, `lowest-point` (stored sample nodes) and `named-place` (the OSM `place` node nearest the
  centre, sample nearest to it).

## Licences

* **Elevation: Copernicus DEM GLO-30**, tiles from the AWS Open Data bucket `copernicus-dem-30m`
  (`Copernicus_DSM_COG_10_N50_00_E029_00_DEM`, 29,633,131 bytes, SHA-256 in the summary). Licence
  "COP-DEM-GLO-30-F Global 30m Full, Free & Open" ("Licence for the use of the Copernicus WorldDEM-30"), in
  the PDF <https://dataspace.copernicus.eu/sites/default/files/media/files/2025-06/copernicus_contributing_mission_data_access_v2_cop_dem_licenses.pdf>
  (the same file `tools/atlas-prep` cached; pages 22 to 24 are the GLO-30-F text). The Article 6(b)
  notice and 6(c) sentence are copied from that text with `WorldDEM-30` (not `-90`) and no trade-mark sign, as
  the PDF has it, and are in the manifest `attribution` and in the pack's `ATTRIBUTION.md`. Not verified: that
  the bucket data is under the -F licence (taken from the bucket's registry page, not re-checked).
* **Infrastructure: OpenStreetMap**, (c) OpenStreetMap contributors, ODbL 1.0
  (<https://www.openstreetmap.org/copyright>). Share-alike applies to the OSM-derived content of `world.json`;
  whether the pack counts as a Produced Work or a Derivative Database has not been assessed. Confirm before
  publishing the pack.

## Limits

* GLO-30 is a **surface model**: heights include tree canopy and buildings, so a building footprint sits on a
  raised bump and a road under trees reads high. It is 30 m resolution (the lattice samples it 1:1); it is not
  terrain for engineering, line-of-sight or navigation.
* Buildings are oriented boxes, not footprints; heights come from tags or defaults (6 m), so most are 6 m.
  Multipolygon building relations are not read. Footprints touching the box edge are dropped.
* Heights are above the EGM2008 geoid, not WGS84 ellipsoid heights.
* OSM positions are as mapped (crowd-sourced, a few metres off); the preview shows buildings on the streets and the
  tower line straight, but nothing was checked against imagery.
* Results are indicative and not validated for operational planning.
