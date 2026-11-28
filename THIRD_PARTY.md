# Third-party software and data

## Native libraries

| Component | Version | Licence | Use |
| --- | --- | --- | --- |
| [MuJoCo](https://github.com/google-deepmind/mujoco) | 3.17.0 (pinned SHA-256 in `scripts/setup.ps1`) | Apache-2.0 | 3D scene, height-field terrain, ray queries, offscreen rendering in the `gor-view3d` worker. Its own notices ship as `third_party/mujoco-3.17.0/THIRD_PARTY_NOTICES.txt`. |

## Rust crates (selected; the full, pinned set is `Cargo.lock`)

| Crate | Version | Licence | Note |
| --- | --- | --- | --- |
| `mujoco-rs` | 7.1.0+mj-3.17.0 | MIT OR Apache-2.0, **with an added clause** | The licence file adds a reservation of rights against text and data mining and AI training. Using the crate as a dependency is unaffected. Flagged for the team's own licence review. |
| `egui`, `eframe`, `egui_kittest` | 0.37 | MIT OR Apache-2.0 | User interface and headless UI tests. |
| `serde`, `serde_json` | 1 | MIT OR Apache-2.0 | Serialisation. |
| `sha2` | 0.10 | MIT OR Apache-2.0 | Content hashes and digests. |
| `libm` | 0.2 | MIT OR Apache-2.0 | Platform-independent maths in the deterministic terrain generator. |
| `earcutr` | 0.4 | ISC | Polygon triangulation for the atlas. |
| `clap` | 4 | MIT OR Apache-2.0 | Command-line parsing. |
| `zip` | 2 | MIT | Run bundles. |

## Data

See `assets/atlas/ukraine-region/ATTRIBUTION.md` for the exact credit and notice lines.

| Dataset | Version | Licence | Use |
| --- | --- | --- | --- |
| Natural Earth vectors | 5.1.2 (2022-05-13) | Public domain | Country outlines (three boundary conventions), lakes, rivers, populated places in the regional reference atlas. |
| Copernicus DEM GLO-90 | 2021 release, AWS Open Data copy | Copernicus DEM licence ("Full, Free & Open"), attribution and modified-data notice required | A 60″ resampled relief overview in the atlas. |
| OpenStreetMap | per extract date | ODbL 1.0 | Building footprints in real-terrain exercise packs only (realism track). Not used by Ridge Road. |

Ridge Road, its terrain, facilities and vehicle profiles are fictional and authored for this project.
