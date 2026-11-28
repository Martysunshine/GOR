# atlas-prep: build the `ukraine-region` atlas pack

One-time data preprocessing for the offline regional atlas. `prepare_atlas.py` downloads the
source data once, derives the pack in `assets/atlas/ukraine-region/`, checks it, and writes a
QA picture. The application never runs this; it only reads the pack.

## Setup (once)

Python 3.13 on Windows x64. From the repository root, in PowerShell:

```powershell
C:\Python313\python.exe -m venv tools\atlas-prep\.venv
tools\atlas-prep\.venv\Scripts\python -m pip install -r tools\atlas-prep\requirements.txt
```

`requirements.txt` pins `rasterio==1.5.2` (bundles GDAL 3.12.2), `numpy==2.5.5` and
`shapely==2.2.0` (bundles GEOS 3.14.1). The vector bytes depend on GEOS, so a different shapely
version may change the content hash.

## Run

```powershell
tools\atlas-prep\.venv\Scripts\python tools\atlas-prep\prepare_atlas.py
```

No arguments. The first run needs network access and downloads about 160 MB. Every later run
uses only `tools/atlas-prep/cache/` and makes no requests (about 70 seconds: two relief grids, the land masks and the vectors). With the same
cache the pack files are byte-identical from run to run.

`tools/atlas-prep/.venv/` and `tools/atlas-prep/cache/` are git-ignored. Raw downloads must
never be committed; only the derived pack under `assets/atlas/ukraine-region/` is.

## Sources

| Source | What is fetched | Where it lands in `cache/` |
| --- | --- | --- |
| Natural Earth 5.1.2 (tag `v5.1.2`, commit `f1890d9f`, 2022-05-13), public domain | eight GeoJSON files from `raw.githubusercontent.com/nvkelso/natural-earth-vector/v5.1.2/geojson/` (the six country/lake/river/place files, 57 MB, plus `ne_10m_admin_1_states_provinces` 41 MB and `ne_10m_roads` 50 MB), each checked against a pinned SHA-256 (the two newest also against the git blob ids of the tagged tree) | `natural_earth/` |
| Copernicus DEM GLO-90, 2021 release, AWS Open Data bucket `copernicus-dem-90m` | `tileList.txt` (1.1 MB) and, for each of the 426 existing 1°×1° tiles in the bounds, the header plus the coarsest internal overview of the COG, read with two HTTP range requests (102 MB in total, of 1.7 GB of objects) | `dem/tileList.txt`, `dem/tiles/<tile>.npy` (float32 overview) and `<tile>.json` (URL, ETag, Content-Length, Last-Modified, bytes fetched, overview shape and bounds) |

Also kept in the cache: `dem/missing_check.json` (HTTP status of a HEAD request for each of the
22 tiles that `tileList.txt` omits; all 404), `retrieval.json` (dates on which anything was
downloaded), `staging/` (the pack as built, before it is checked) and `preview.png`.

Requests carry the User-Agent `atlas-prep/1.0` and nothing else that identifies the user.
Failed requests are retried up to six times with exponential backoff.

## Outputs

Everything in `assets/atlas/ukraine-region/`:

| File | Content |
| --- | --- |
| `manifest.json` | pack description, source and licence records, every input (URL, bytes, SHA-256 or ETag), every asset (bytes, SHA-256) and the `content_hash` |
| `relief_60s.i16le.bin` | 1920 × 840 int16 little-endian metres, row 0 northernmost, column 0 westernmost, 60″ cells, no-data −32768 |
| `relief_mask.u8.bin` | 1920 × 840 bytes; bit 0 = source tile present and elevation finite, bit 1 = cell centre inside Natural Earth land |
| `relief_ukraine_30s.i16le.bin` | Ukraine detail relief: 2220 × 1032 int16 little-endian metres, 30″ cells, over 22.0–40.5°E, 44.0–52.6°N (west and north edges 22.0°E / 52.6°N), row 0 northernmost, no-data −32768; built from the same 12″ overview pixels by exact area averaging |
| `relief_ukraine_30s_mask.u8.bin` | 2220 × 1032 bytes, same two mask bits |
| `oblasts_ukr.json` | the 27 first-level divisions of Ukraine in the `ukr` convention (24 oblasts, Crimea, Kyiv City, Sevastopol) from Natural Earth admin-1 |
| `roads_ukr.json` | Natural Earth major and secondary highways inside Ukraine (coarse, incomplete, 90 pieces) |
| `countries_ukr.json`, `countries_pol.json`, `countries_defacto.json` | country polygons in the three boundary variants |
| `lakes.json`, `rivers.json`, `places.json` | lake polygons, river centre lines, populated places |
| `ATTRIBUTION.md` | sources, licences, required credit lines, boundary convention, what the relief is |

Vector files are compact UTF-8 JSON with sorted keys and one trailing newline. Coordinates are
integers, `round(degrees * 10000)`, in `[lon, lat]` order. Features are sorted by `id`.

- Polygon rings are closed, outer ring first, outer rings counter-clockwise and holes clockwise.
  Polygons of a feature are ordered largest first. Every polygon is valid after rounding.
- `id`: countries use `ADM0_A3`; lakes, places and oblasts use Natural Earth's `ne_id`; roads have none and use a hash of name and geometry; rivers have no
  `ne_id` in the source, so they use `<rivernum>-<feature class>` such as `116-river` and
  `116-lake-centerline`. A repeated id would get the suffix `-2`, `-3`, ... in an order defined
  by the feature content; none repeats in this pack.
- `props` values are strings. A source value that is null, empty or Natural Earth's `-99`
  placeholder is left out (Kosovo has no `iso_a3`).
- A lake or river without a name in the source has `"name": ""`.

`content_hash` is the SHA-256 of the lines `<sha256>  <path>\n` for every asset in path order,
the same text `sha256sum` prints. To recompute it from Git Bash inside the pack directory:

```sh
sha256sum ATTRIBUTION.md countries_*.json lakes.json oblasts_ukr.json places.json relief_*.bin rivers.json roads_ukr.json | sed 's/ \*/  /' | LC_ALL=C sort -k2 | sha256sum
```

## How the relief is derived

Tile and cell edges all fall on a quarter-arc-second lattice. The script computes the overlap
of every 60″ cell with every overview pixel as exact integers and takes the area-weighted mean
in integer arithmetic (heights as 1/1024 m fixed point, rounded half up to whole metres), so
the result does not depend on floating-point summation order.

Source tiles are shifted north-west by half a native pixel (1.5″, or 2.25″ in longitude from
50°N) relative to their nominal degree cell. A cell counts as valid when at least half of its
area is covered by finite source pixels; that is the case exactly when the tile that nominally
contains the cell exists. Cells on the south and east edges of the bounds are averaged over the
part of their area that the fetched tiles cover (96 to 97.5 %).

## The Ukraine detail relief

`relief_ukraine_30s.i16le.bin` uses the same code path as the 60″ grid (`build_relief(grid, tiles)`):
the overlap of every 30″ cell with every cached 12″ overview pixel as exact integers, area-weighted
mean, no nearest-neighbour sampling. Its box (lon 22.0–40.5°E, lat 44.0–52.6°N) has edges on whole
multiples of 60″, so each 60″ cell is exactly four detail cells; the script checks that the mean of
the four equals the 60″ value to within 1 m (largest difference found: 0.75 m over 554,760 cells).
Ukraine itself spans about 22.1–40.2°E and 44.4–52.4°N. The 30″ mask has the same two bits; its
land bit tests the 30″ cell centre against the same Natural Earth land polygons.

## Oblasts, highways and places

* `oblasts_ukr.json`: Natural Earth admin-1 features with `ADM0_A3` = `UKR` plus the two Crimean
  features (`UA-43`, `UA-40`), which the source files under `RUS` in its default layer. They are
  included because the pack's `ukr` country layer shows Crimea in Ukraine; each oblast keeps the
  source attribution in `props.source_adm0_a3`. The 27 polygons are simplified together
  (`shapely.coverage_simplify`) so that shared borders stay shared. Props: `iso_3166_2`,
  `name_uk`, `adm1_code`, `kind`, `source_adm0_a3`. Kyiv City is a hole in the Kyiv Oblast polygon.
* `roads_ukr.json`: road segments of type "Major Highway" (6) and "Secondary Highway" (84),
  clipped to the `ukr` Ukraine outline. Natural Earth has only these coarse trunk roads; railways
  are not included. Not a road map.
* Places: nothing added. All 55 places of `ne_10m_populated_places_simple` inside Ukraine are in
  `places.json` (43 over 100,000 people, every oblast centre); the script asserts this.

## Checks the script runs

The pack is first written to `cache/staging/` and checked there. It is copied to
`assets/atlas/ukraine-region/` only if every check passes; a failed run exits with an error and
leaves the committed pack untouched. The checks, whose values are printed:

- grid shape 1920 × 840; no-data cells and mask bit 0 agree everywhere; the same for the 30″ grid
  (2220 × 1032), plus Kyiv, a Carpathian maximum above 1700 m, a Crimean maximum of 900–1600 m,
  and agreement with the 60″ grid;
- Kyiv (50.45°N, 30.52°E) between 80 and 220 m;
- a Carpathian maximum above 1500 m within 47.5–49.5°N, 22–26°E;
- the open Black Sea at 43.5°N, 34.0°E is no-data;
- share of cells with bit 0 between 0.80 and 0.99;
- every layer: unique sorted ids, string props, integer coordinates inside the bounds, closed
  and correctly oriented rings;
- point-in-polygon on the written files: Simferopol in `UKR` for `ukr` and `pol` and in `RUS`
  for `defacto`; Kyiv in `UKR`, Warsaw in `POL`, Chisinau in `MDA`, Minsk in `BLR` in all three.

- oblasts: 27 features; Simferopol, Sevastopol, Kyiv (Kyiv City), Lviv, Kharkiv, Odesa, Uzhhorod
  and Dnipro fall in the right oblast; oblasts and the `ukr` outline differ by under 0.05 deg²;
- every oblast centre and at least 40 places over 100,000 people are in `places.json`.

It also lists the places whose Natural Earth country differs from the polygon they fall in (six
Crimean towns in the `ukr` and `pol` variants; see "Things to know").

`cache/preview.png` is a hillshaded, tinted render of the 30″ Ukraine relief in the pack projection with
Ukraine's border (bold), neighbouring borders (grey), oblast borders (purple), highways (orange), lakes, larger
rivers and the 45 largest places in the box. Open it to confirm by eye that north
is up, that the Carpathian arc and the Crimean mountains sit inside the outlines, and that
there is no border across the Perekop isthmus. Dark blocks at sea are missing source tiles.

## Things to know about the data

- `places.json` is one layer for all boundary variants. Its `adm0name` is Natural Earth's de
  facto attribution: Dzhankoy, Kerch, Sevastopol, Simferopol, Yalta and Yevpatoriya carry
  `adm0name` "Russia" even though the default `ukr` outlines place them in Ukraine.
- `capital` is "1" for every feature class containing "capital", which includes regional
  capitals (`Admin-1 capital`). National capitals are `featurecla` = `Admin-0 capital`.
- The point-of-view country files carry short names in `NAME_LONG`: "Russia", "Czechia",
  "Bosnia and Herz." in `ukr` and `pol`, against "Russian Federation", "Czech Republic",
  "Bosnia and Herzegovina" in `defacto`.
- The `ukr` layer has no Kosovo feature (23 countries; the other two have 24).
- Each country is simplified on its own, so neighbours overlap or gap by slivers up to the
  0.004° tolerance (about 50 km² of overlap in total across all borders in the pack).
- The lowest valid cell is −140 m in the Kryvyi Rih open-pit mines; the highest is 5257 m on
  Elbrus. Both are real features of the surface model, averaged over one cell.
- Natural Earth 5.1.2 dates from May 2022. The Kakhovka Reservoir is still drawn.

## Licence wording

The two Copernicus notices in `manifest.json` and `ATTRIBUTION.md` were copied on 2026-11-28
from Article 6(b) and 6(c) of the "Licence for the use of the Copernicus WorldDEM™-90" in
<https://dataspace.copernicus.eu/sites/default/files/media/files/2025-06/copernicus_contributing_mission_data_access_v2_cop_dem_licenses.pdf>
(SHA-256 `bb4a01dcd7f61acefa81c9ccd76af975e12096158169acf0d7b5c44c26c8701f`, pages 19–21). They
are constants in the script. If that document changes, re-read it and update `DEM_CREDIT` and
`DEM_NOTICE`.

## Refreshing the data

Delete `tools/atlas-prep/cache/`, set `RETRIEVED` and `PACK_VERSION` at the top of
`prepare_atlas.py` to the new date, and run again. The script refuses to build if the cache was
downloaded on a date other than `RETRIEVED`, so the pack cannot carry a wrong retrieval date.
