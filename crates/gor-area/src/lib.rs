//! # gor-area
//!
//! Builds a normal `real_terrain` exercise pack for any area of Ukraine from Copernicus GLO-30
//! elevation and OpenStreetMap infrastructure (terrain, power towers, poles and lines, buildings and
//! roads 1:1 from the data). A separate executable: the desktop app spawns `gor-area` and reads its
//! JSON progress lines; the app itself has no network code, and `gor-app`, `gor-cli` and `gor-ui` must
//! never depend on this crate.
//!
//! Civilian infrastructure inspection only: features tagged `military=*` (and a 150 m buffer round
//! them) are excluded, operator names are never copied, nothing is ranked or targeted.

#![forbid(unsafe_code)]

pub mod area;
pub mod build;
pub mod cache;
pub mod cli;
pub mod dem;
pub mod error;
pub mod extract;
pub mod geo;
pub mod net;
pub mod osm;
pub mod pack;
pub mod proj;
pub mod viewport;
pub mod world;
