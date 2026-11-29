//! # gor-area
//!
//! Builds a normal `real_terrain` exercise pack for any area of Ukraine from Copernicus GLO-30
//! elevation and OpenStreetMap infrastructure (terrain, power towers, poles and lines, buildings and
//! roads 1:1 from the data), plus display-only map layers (`layers.json`: land cover, water, the road, rail
//! and river network, power lines and mapped trees) and, on request, a cloud-masked Copernicus Sentinel-2 true-colour composite or a user-supplied
//! GeoTIFF as satellite imagery (`imagery.png` + `imagery.json`, see [`imagery`] and [`userimagery`]). A separate executable: the desktop app spawns `gor-area` and reads its
//! JSON progress lines; the app itself has no network code, and `gor-app`, `gor-cli` and `gor-ui` must
//! never depend on this crate.
//!
//! Civilian infrastructure inspection only: features tagged `military=*` (and a 150 m buffer round
//! them) are excluded, operator names are never copied, nothing is ranked or targeted.

#![forbid(unsafe_code)]

pub mod area;
pub mod bare;
pub mod build;
pub mod cache;
pub mod cli;
pub mod dem;
pub mod error;
pub mod extract;
pub mod geo;
pub mod imagery;
pub mod layers;
pub mod net;
pub mod osm;
pub mod pack;
pub mod proj;
pub mod raster;
pub mod userimagery;
pub mod viewport;
pub mod world;
