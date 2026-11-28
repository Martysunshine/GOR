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
uses only `tools/atlas-prep/cache/` and makes no requests (about 10 seconds). With the same
cache the pack files are byte-identical from run to run.

`tools/atlas-prep/.venv/` and `tools/atlas-prep/cache/` are git-ignored. Raw downloads must
never be committed; only the derived pack under `assets/atlas/ukraine-region/` is.

## Sources

| Source | What is fetched | Where it lands in `cache/` |
| --- | --- | --- |
| Natural Earth 5.1.2 (tag `v5.1.2`, commit `f1890d9f`, 2022-05-13), public domain | six GeoJSON files from `raw.githubusercontent.com/nvkelso/natural-earth-vector/v5.1.2/geojson/`, 57 MB, each checked against a pinned SHA-256 | `natural_earth/` |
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
| `countries_ukr.json`, `countries_pol.json`, `countries_defacto.json` | country polygons in the three boundary variants |
| `lakes.json`, `rivers.json`, `places.json` | lake polygons, river centre lines, populated places |
| `ATTRIBUTION.md` | sources, licences, required credit lines, boundary convention, what the relief is |

Vector files are compact UTF-8 JSON with sorted keys and one trailing newline. Coordinates are
integers, `round(degrees * 10000)`, in `[lon, lat]` order. Features are sorted by `id`.

- Polygon rings are closed, outer ring first, outer rings counter-clockwise and holes clockwise.
  Polygons of a feature are ordered largest first. Every polygon is valid after rounding.
- `id`: countries use `ADM0_A3`; lakes and places use Natural Earth's `ne_id`; rivers have no
  `ne_id` in the source, so they use `<rivernum>-<feature class>` such as `116-river` and
  `116-lake-centerline`. A repeated id would get the suffix `-2`, `-3`, ... in an order defined
  by the feature content; none repeats in this pack.
- `props` values are strings. A source value that is null, empty or Natural Earth's `-99`
  placeholder is left out (Kosovo has no `iso_a3`).
- A lake or river without a name in the source has `"name": ""`.

`content_hash` is the SHA-256 of the lines `<sha256>  <path>\n` for every asset in path order,
the same text `sha256sum` prints. To recompute it from Git Bash inside the pack directory:

```sh
sha256sum ATTRIBUTION.md countries_*.json lakes.json places.json relief_*.bin rivers.json | sed 's/ \*/  /' | LC_ALL=C sort -k2 | sha256sum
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

## Checks the script runs

The pack is first written to `cache/staging/` and checked there. It is copied to
`assets/atlas/ukraine-region/` only if every check passes; a failed run exits with an error and
leaves the committed pack untouched. The checks, whose values are printed:

- grid shape 1920 × 840; no-data cells and mask bit 0 agree everywhere;
- Kyiv (50.45°N, 30.52°E) between 80 and 220 m;
- a Carpathian maximum above 1500 m within 47.5–49.5°N, 22–26°E;
- the open Black Sea at 43.5°N, 34.0°E is no-data;
- share of cells with bit 0 between 0.80 and 0.99;
- every layer: unique sorted ids, string props, integer coordinates inside the bounds, closed
  and correctly oriented rings;
- point-in-polygon on the written files: Simferopol in `UKR` for `ukr` and `pol` and in `RUS`
  for `defacto`; Kyiv in `UKR`, Warsaw in `POL`, Chisinau in `MDA`, Minsk in `BLR` in all three.

It also lists the places whose Natural Earth country differs from the polygon they fall in (six
Crimean towns in the `ukr` and `pol` variants; see "Things to know").

`cache/preview.png` is a hillshaded, tinted render in the pack projection with the `ukr`
outlines, lakes, larger rivers and the 30 largest places. Open it to confirm by eye that north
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
