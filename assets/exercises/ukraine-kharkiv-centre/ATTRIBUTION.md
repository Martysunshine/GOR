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

## 2. Infrastructure: OpenStreetMap

© OpenStreetMap contributors (ODbL 1.0). Data from <https://www.openstreetmap.org/copyright>, extracted on 2026-11-28
through the Overpass API (OSM data as of 2026-11-29T00:46:18Z), licensed under the Open Database Licence (ODbL) 1.0,
<https://opendatacommons.org/licenses/odbl/1-0/>.

Used: `power=tower`, `power=pole`, `power=line`, `power=substation`, `building=*` footprints (ways and
`type=multipolygon` relations), `highway=trunk|primary|secondary|tertiary|unclassified|residential`, and
`place=*` names.
Changes made: buildings are reduced to their minimum rotated rectangle with a height from the
`height` or `building:levels` tag (default 6 m); substations become fixed-size depot boxes at their
mapped position; poles are thinned to one per 100 m; features are
clipped to the exercise area; operator tags are not copied. Features tagged `military=*`,
`landuse=military` or `building=bunker|military|barracks` (and anything within 150 m of them) are excluded.

The ODbL share-alike and attribution terms apply to the OpenStreetMap-derived content of
`world.json`. Whether the pack as a whole is a "Produced Work" or a "Derivative Database" has not
been assessed by the tool's author; the owner should confirm before publishing the pack.

## 3. Coordinate frame

Local transverse Mercator: `+proj=tmerc +lat_0=49.9665507 +lon_0=36.1884799 +k=1 +x_0=0 +y_0=0 +ellps=WGS84 +units=m +no_defs`; origin at lon 36.1884799, lat 49.9665507
is local (0, 0); x east, y north, metres.
