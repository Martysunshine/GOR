# Attribution: exercise pack `ukraine-kharkiv-centre`

Real terrain and real OpenStreetMap infrastructure for an area in Ukraine
(36.18848E to 36.29568E, 49.94924N to 50.03560N). Source data was
retrieved on 2026-11-28 and processed with `gor-area v0.1.0`. The pack is a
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
  - `Copernicus_DSM_COG_10_N49_00_E036_00_DEM` (43,410,010 bytes, SHA-256 `cfa29750973324d57fe36f8e0d73f05fc4599b09cb7445f54c515689591d4423`)
  - `Copernicus_DSM_COG_10_N50_00_E036_00_DEM` (29,768,184 bytes, SHA-256 `fe716df25eaee9290c6f7a926fcbe1ec35c55dbb6fbf5f0b8a93272ddae44daa`)
- Licence: "Licence for Copernicus DEM instance COP-DEM-GLO-30-F Global 30m Full, Free & Open"
  (Licence for the use of the Copernicus WorldDEM-30), in
  <https://dataspace.copernicus.eu/sites/default/files/media/files/2025-06/copernicus_contributing_mission_data_access_v2_cop_dem_licenses.pdf>. The wording of Articles 6(b) and 6(c) below was read from that PDF's
  COP-DEM-GLO-30-F text. That the bucket's data is distributed under the -F licence is taken
  from the bucket's registry page and was not otherwise verified.

Notice required by Article 6(b) for adapted or modified data (the heights here are resampled and
rounded to 0.1 m), quoted exactly:

> produced using Copernicus WorldDEM-30 © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018 provided under COPERNICUS by the European Union and ESA; all rights reserved

Sentence required by Article 6(c), quoted exactly:

> The organisations in charge of the Copernicus programme by law or by delegation do not incur any liability for any use of the Copernicus WorldDEM-30

Under Article 6(e), anyone who redistributes this pack or its terrain files must keep both notices
and pass on the same obligations. Under Article 6(d), nothing here is endorsed by the data
provider, the licensor or any entity in charge of the Copernicus programme. Copernicus is a trade
mark owned by the European Union; WorldDEM is a trade mark owned by Airbus Defence and Space GmbH.

How the terrain was made: for each lattice sample (30 m spacing) the position in the local frame
was converted to longitude/latitude and the DEM was sampled bilinearly, then rounded to 0.1 m.
Bare-earth correction: before rounding, samples under or within 30 m of building footprints and under forest,
park and orchard areas were replaced by ground interpolated from the surrounding open ground (a harmonic fill, never
above the surface model), so the stored terrain is approximately bare earth there.
Building heights that are not mapped in OpenStreetMap were estimated from the same surface model
where the estimate is confident (the surface inside the footprint against the ground around it).

## 2. Infrastructure: OpenStreetMap

© OpenStreetMap contributors (ODbL 1.0). Data from <https://www.openstreetmap.org/copyright>, extracted on 2026-11-28
from a Geofabrik regional extract of OpenStreetMap (Extract: Geofabrik GmbH, 2026-11-27; OSM data as of 2026-11-27T21:21:21Z), licensed under the Open Database Licence (ODbL) 1.0,
<https://opendatacommons.org/licenses/odbl/1-0/>.

Used: `power=tower`, `power=pole`, `power=line`, `power=substation`, `building=*` footprints (ways and
`type=multipolygon` relations), `highway=trunk|primary|secondary|tertiary|unclassified|residential`, and
`place=*` names.
For the map layers (`layers.json`, display only): `landuse=forest|farmland|meadow|grass|orchard|vineyard|allotments|residential|industrial|commercial|retail|cemetery|railway|recreation_ground|reservoir|basin`,
`natural=wood|scrub|grassland|heath|wetland|water|sand|beach|tree`, `leisure=park|garden|pitch|golf_course`, `water=*`
and `waterway=riverbank` areas (ways and multipolygon relations), all `highway=*` roads and paths,
`railway=rail|light_rail|narrow_gauge|tram|subway`, `waterway=river|stream|canal` and `power=line|minor_line`.
Changes made: buildings are reduced to their minimum rotated rectangle with a height from the
`height` or `building:levels` tag, else estimated from the Copernicus surface model where that is
confident, else a class default (6 m; 3 m for garages, sheds and kiosks); substations become fixed-size
depot boxes at their mapped position; poles are thinned to one per 100 m; features are
clipped to the exercise area; operator tags are not copied. Map-layer features are projected to the local frame, clipped to the exercise area, simplified (about 0.5 m; 1.5 m for paths and tracks) and rounded to whole millimetres; lines in tunnels or culverts are left out; line widths come from the `width` or `lanes` tag or a per-class default. Features tagged `military=*`,
`landuse=military` or `building=bunker|military|barracks` (and anything within 150 m of them) are excluded.

The ODbL share-alike and attribution terms apply to the OpenStreetMap-derived content of
`world.json` and `layers.json`. Whether the pack as a whole is a "Produced Work" or a "Derivative Database" has not
been assessed by the tool's author; the owner should confirm before publishing the pack.

## 3. Coordinate frame

Local transverse Mercator: `+proj=tmerc +lat_0=49.9665507 +lon_0=36.1884799 +k=1 +x_0=0 +y_0=0 +ellps=WGS84 +units=m +no_defs`; origin at lon 36.1884799, lat 49.9665507
is local (0, 0); x east, y north, metres.

## 4. Satellite imagery: Copernicus Sentinel-2

Contains modified Copernicus Sentinel data 2026.

- Scenes (5, MGRS tile 36UYA, relative orbit 64, all within 2024-11-29 to 2026-11-29):
  - `S2A_36UYA_20260701_1_L2A`, acquired 2026-07-01T08:46:32.560000Z UTC; scene cloud cover 0.80 % as reported by the provider; 97.5 % of the field clear in its scene classification
  - `S2B_36UYA_20260803_0_L2A`, acquired 2026-08-03T08:46:16.278000Z UTC; scene cloud cover 0.08 % as reported by the provider; 99.3 % of the field clear in its scene classification
  - `S2C_36UYA_20260818_0_L2A`, acquired 2026-08-18T08:46:13.725000Z UTC; scene cloud cover 0.20 % as reported by the provider; 99.2 % of the field clear in its scene classification
  - `S2B_36UYA_20260823_0_L2A`, acquired 2026-08-23T08:46:12.714000Z UTC; scene cloud cover 0.00 % as reported by the provider; 99.1 % of the field clear in its scene classification
  - `S2A_36UYA_20260909_1_L2A`, acquired 2026-09-09T08:46:30.539000Z UTC; scene cloud cover 0.24 % as reported by the provider; 100.0 % of the field clear in its scene classification
- Product: Copernicus Sentinel-2 Level-2A surface reflectance, bands B04 (red), B03 (green) and B02 (blue) at 10 m
  (reflectance = DN x 0.0001 + offset, offset 0 as stated per scene) and the 20 m scene classification (SCL).
- Source: Cloud Optimized GeoTIFFs of the AWS Open Data registry "Sentinel-2 Cloud-Optimized GeoTIFFs"
  (<https://registry.opendata.aws/sentinel-2-l2a-cogs/>), e.g. <https://sentinel-cogs.s3.us-west-2.amazonaws.com/sentinel-s2-l2a-cogs/36/U/YA/2026/7/S2A_36UYA_20260701_1_L2A/B04.tif>, found through the Element 84 Earth Search
  STAC API (<https://earth-search.aws.element84.com/v1>, collection `sentinel-2-l2a`); read on 2026-11-29.
- Licence: Copernicus Sentinel data are free, full and open (Legal Notice on the use of Copernicus Sentinel
  Data and Service Information); modified data carry the notice "Contains modified Copernicus Sentinel data [year]" given above. Nothing
  here is endorsed by the European Union, ESA or the data distributors.

How the image was made (`imagery.png`, `imagery.json`; display only, not part of the simulation):

1. Reading: only the header and the tiles under the field of each band were read, by HTTP range requests.
2. Composite: for every 10 m pixel and band, the median of the scenes whose scene classification there is
   vegetation, not vegetated, water or unclassified (SCL 4-7); saturated (1), dark area / shadow (2), cloud shadow (3),
   cloud (8, 9), thin cirrus (10) and snow (11) pixels were left out. 0 of 820638 source pixels were clear in no scene
   and took the median of every scene with data there instead.
3. Grid: every pixel of the output grid (the terrain rectangle at 6.497 m (5 m was asked for; the grid was made coarser to keep the PNG within 4 MB), 1182 x 1477 pixels, north row
   first) was mapped from the local frame to longitude/latitude and on to the tile's UTM zone (EPSG:32636) and
   interpolated from the composite with a Lanczos-3 kernel (bilinear next to missing data). The bands are 10 m data:
   the 6.497 m grid is resampled from them for display and holds no finer detail.
4. Colour: one linear stretch for all three bands together (so the colour balance of the reflectances is kept), from
   the 1 % to the 99 % point of the field's red, green and blue reflectances (0.0217 to 0.2188), then
   gamma 1/1.25, saturation x1.15 about the luma, and an unsharp mask on the luma (Gaussian sigma 1 output
   pixels, amount 0.5). These are global tone curves and an edge contrast filter: nothing was painted in.

The image shows the ground as captured between 2026-07-01 and 2026-09-09: buildings, roads and vegetation in it may
differ from today and from the OpenStreetMap content of the pack.
