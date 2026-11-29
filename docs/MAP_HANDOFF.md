# Map and real-terrain fields: handoff for merging

This file is for anyone who merges this branch and wants to use the real-terrain map work. It covers what the
branch contains, how to open it, and how to rebuild or refresh the data.

## What is in the branch (nothing to download)

Everything needed to open the fields is committed under `assets/exercises/` as byte-exact, hash-verified packs.
`.gitattributes` marks `assets/**` as `-text`, so line endings cannot change the hashes.

| Pack | Area | Size | Contents |
| --- | --- | --- | --- |
| `ukraine-kharkiv-centre` | Kharkiv city centre, 49.97–50.02 N, 36.19–36.27 E | ~13 MB | 29,120 buildings, 366 power towers, 88 substations, 7,410 land-cover areas, 19,468 road/rail/river/power lines, 5,360 mapped trees, 8 km road route, 4.4 km power-line flight |
| `ukraine-kharkiv-north` | north-west outskirts (Mala Danylivka), centre 50.080 N 36.165 E, 6 km | ~6 MB | 11,855 buildings, 316 towers, 51 substations, 868 areas, 5,411 lines, 8 km route, 10.2 km flight |
| `ukraine-kharkiv-southeast` | south-east belt, centre 49.870 N 36.498 E, 6 km | ~1.8 MB | 4,493 buildings, 286 towers, 5 substations, 487 areas, 1,123 lines, 8 km route, 9.4 km flight |
| `ukraine-fastiv-power` | Fastiv (Kyiv oblast) sample | ~0.6 MB | older sample, no map layers |
| `ridge-road` | fictional 80 km exercise | – | the canonical deterministic exercise; unchanged |

Each real pack also has `fixtures/real-terrain/<id>.summary.json`. It records the provenance, the counts, the rules
applied and the content hash.

Each real-terrain pack holds:
- `terrain/` holds Copernicus GLO-30 elevation with a **bare-earth correction**: building footprints and woods/parks
  are filled from the surrounding open ground. The lowering is capped at 80 m under buildings and 35 m under
  vegetation, so real hills under large woods are kept.
- `world.json` holds the simulation objects: every usable OSM building footprint (heights from `height`, then
  `building:levels`, then a surface-model estimate, then a default; the summary counts which rule was used), power
  towers and poles, substations, one road route and one power-line flight path.
- `layers.json` holds the map context (land cover, water, the road/rail/river network, power lines, mapped trees).
  It is display and 3D only: it is not simulated, not editable, and not part of the state hash.
- `imagery.png` + `imagery.json` (all three Kharkiv packs; scene S2B_36UYA_20260823, 0 % cloud) hold Sentinel-2 true-colour satellite imagery at 10 m/px.
- `ATTRIBUTION.md` holds the OpenStreetMap (ODbL 1.0), Copernicus DEM and Copernicus Sentinel notices.

Military-tagged OSM features (military=*, landuse=military, bunker/military/barracks buildings) and a 150 m buffer
round them are excluded from every class and layer by design.

## How to open the fields

```
dev                 # build and launch the desktop app (Windows; see README "Quick start")
```
Start screen → "Sample real areas (bundled)" → pick a Kharkiv field. In the exercise view, the layer panel has
toggles for Land cover, Water, Roads & rail, Power lines and Satellite, plus a legend. The 3D panel has a
Satellite / Map ground switch. Headless:
```
gor-headless pack verify
gor-headless state --exercise ukraine-kharkiv-centre --tick 10
```

## How to rebuild or refresh the data

The packs are built by `gor-area` (`crates/gor-area`, the only networked component). OSM comes from Overpass or,
more reliably, a Geofabrik Ukraine extract (~0.9 GB download, ~1.7 GB index; it can be deleted after the build).

```
gor-area extract download --dest <dir> --yes
gor-area extract index --pbf <dir>/ukraine-<date>.osm.pbf --cache-dir <index-dir>
gor-area build --id ukraine-kharkiv-north --title "Kharkiv north-west outskirts (Ukraine, real terrain)" \
  --centre 50.080,36.165 --size-km 6 --source extract --extract-dir <index-dir> \
  --cache-dir <cache> --out <out>/ukraine-kharkiv-north --progress json
gor-area imagery --pack <out>/ukraine-kharkiv-north      # adds Sentinel-2 imagery (AWS open data)
```
To install a pack, copy it into `assets/exercises/<id>` and its summary into `fixtures/real-terrain/`. The summary
needs a `selection_note`. Then run `cargo test -p gor-exercise --test kharkiv_pack` and `gor-headless pack verify`.
A newer OSM extract changes the content hashes; that is expected.

Any other area in Ukraine: open the Ukraine map in the app, zoom to street level, "Select field" → "Convert to
field". This fetches the data live, needs Overpass to be answering, and writes into the user profile, not the repo.

## Known limits

- The terrain is a corrected surface model: 30 m posts, so small features and steep banks are smoothed.
- Building heights: where neither `height` nor `building:levels` is mapped, the height is estimated from the
  surface model or set to a 6 m (3 m for garages/sheds) default. The summary has the counts.
- Trees inside mapped woodland in 3D are placed for illustration; mapped single trees are real positions.
- The centre pack is ~13 MB because it keeps every building and the full land cover.
- Public Overpass servers were unreliable while these packs were built; the extract path is the dependable one.
