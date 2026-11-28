# Attribution: atlas pack `ukraine-region` (version 2026.11.29)

Regional reference atlas for 13°E–45°E, 43°N–57°N: Ukraine, Poland, Slovakia, Hungary,
Romania, Moldova, Belarus, western Russia and the areas between them. The pack is
Ukraine-first: Ukraine has its own finer relief (30 arc-second, section 2), its oblasts and a
coarse highway layer; the neighbouring countries only give context. Every source file was
retrieved on 2026-11-28 and processed with `tools/atlas-prep/prepare_atlas.py`. The pack is a
derived, generalised product for geographic reference only. It is not an authority on
international boundaries and must not be used for navigation or engineering.

## 1. Natural Earth: country outlines, lakes, rivers, populated places

- Dataset: Natural Earth 1:10m cultural and physical vectors
- Version: 5.1.2, released 2022-05-13 (git tag `v5.1.2`, commit `f1890d9f152c896d250a77557a5751a93d494776`)
- Source: <https://github.com/nvkelso/natural-earth-vector/tree/v5.1.2> (files under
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
simplified with a tolerance of 0.004° (about 400 m), coordinates rounded to 0.0001°, attributes
reduced to the few listed in `tools/atlas-prep/README.md`. Each country was simplified on its
own, so neighbouring outlines can differ from each other by up to that tolerance.

### Boundary convention

The pack carries three country layers. The application shows `ukr` by default.

- `ukr` (default): Natural Earth Ukraine point-of-view layer: Crimea shown as part of Ukraine, as recognised by the UN General Assembly.
- `pol`: Natural Earth Poland point-of-view layer: Crimea shown as part of Ukraine; Kosovo shown separately.
- `defacto`: Natural Earth default layer: boundaries follow de facto control as of the May 2022 data; Crimea shown as part of Russia.

Natural Earth's default layers show de facto boundaries according to who controls the territory.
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
(`shapely.coverage_simplify`, tolerance 0.004°), so neighbouring oblasts
share their borders exactly; their outer outline can differ from the `ukr` country outline by
the simplification tolerance. Names are Natural Earth's English names (`name_en`, with
"Kyiv Oblast" and "Kyiv City" to tell the two Kyivs apart); `name_uk` is the Ukrainian name.

### Highways

`roads_ukr.json` holds the Natural Earth road segments of type "Major Highway" (6 pieces) or
"Secondary Highway" (84 pieces) that lie inside the `ukr` Ukraine outline, clipped to it and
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
- DOI: <https://doi.org/10.5270/ESA-c5d3d65>
- Licence: "Licence for the use of the Copernicus WorldDEM™-90" (COP-DEM-GLO-90-F, Global 90m
  Full, Free & Open), <https://dataspace.copernicus.eu/sites/default/files/media/files/2025-06/copernicus_contributing_mission_data_access_v2_cop_dem_licenses.pdf>.
  It grants reproduction, distribution, communication to the public, and adaptation,
  modification and combination with other data, free of charge, subject to the notices below.

Notice required by Article 6(b) of that licence for adapted or modified data, quoted exactly:

> produced using Copernicus WorldDEM™-90 © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018 provided under COPERNICUS by the European Union and ESA; all rights reserved

Sentence required by Article 6(c), quoted exactly:

> The organisations in charge of the Copernicus programme by law or by delegation do not incur any liability for any use of the Copernicus WorldDEM™-90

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

How it was made: for each of the 426 one-degree source tiles that exist in the pack bounds,
the coarsest overview stored inside the tile's GeoTIFF was read (12″ × 12″ pixels south of
50°N, 18″ × 12″ from 50°N northwards; the bucket maintainer built these by averaging). Those
pixels were averaged onto the 60″ grid with exact area weights and rounded to whole metres.
The grid has 1920 × 840 cells, row 0 northernmost, int16 little-endian, no-data value -32768.

The source has no tiles over open sea: 22 of the 448 one-degree cells in the pack bounds
are absent and are stored as no-data, never as zero. The source defines no no-data value of its
own, so sea and lake surfaces that fall inside an existing tile keep the producer's
water-surface height (about 0 m for the Black Sea, the Sea of Azov and the Baltic).

### The Ukraine detail relief

`relief_ukraine_30s.i16le.bin` is a second **resampled overview**, at **30 arc-seconds**
(about 0.93 km north–south and 0.6 km east–west at 50°N), over a Ukraine bounding box of
22.0°E–40.5°E, 44.0°N–52.6°N (2220 × 1032 cells, row 0 northernmost, int16
little-endian, no-data value -32768). Ukraine itself spans about 22.1°E–40.2°E and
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
  where the relief holds -32768.
- Bit 1 (value 2): the centre of the cell lies inside the union of all country polygons of
  `ne_10m_admin_0_countries.geojson` at full source detail. The boundary variants move land
  between countries but not the coastline: the `ukr` file covers exactly the same area, the
  `pol` file differs by about 1 km² on the Croatia–Slovenia border. Natural Earth's 1:10m
  coastline is generalised, so this land flag and the DEM's own shoreline can disagree by a
  cell or two along coasts.

For the detail relief the land flag is the cell centre of the 30″ cell against the same polygons.

A cell with bit 0 set and bit 1 clear is water inside a source tile; a cell with bit 1 set and
bit 0 clear is Natural Earth land with no elevation data.
