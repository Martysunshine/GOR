# 01 · Regional atlas and 3D foundation

**Build outcome.** From a clean checkout, open an offline atlas of Ukraine and its neighbours, enter the fictional Ridge Road exercise, and watch one inspection vehicle move across a small 3D terrain patch. A headless command must produce the same exercise state as the desktop app at a specified tick.

## Instructions for the coding agent

Work in the team's existing GOR / Bullet Proof repository. Inspect its build instructions, lockfile, entry points, assets and tests before editing. Extend the running application. The supplied material contains design documents but no confirmed repository checkout or proof of existing features. Treat the commands below as proposed interfaces. If the repository already has equivalents, use them and record the actual commands at handoff.

The four briefs implement a civilian infrastructure inspection and resilience sandbox. The real regional atlas is for geographic reference. Exercises use authored, local-coordinate terrain, fictional facilities and civilian vehicles. Keep RF emission, military platform profiles, tactical site selection and barrier-breach simulation outside this implementation. This scope applies at every stage.

## Resolve the design decisions first

| Decision from the project notes | Implementation for this build |
| --- | --- |
| Architecture D1–D3 names Rust, MuJoCo, egui and one application. The pasted research note also proposes Bevy. | Default to Rust for state and commands, egui for the atlas and editor, MuJoCo for the exercise viewer and physical bodies. If the shared repo already has a functioning Bevy view, reuse it as the display client after proving it reads the same snapshots. Add no parallel scene editor. |
| The original MAP-001 assumes local extents up to 20 km. The new road example is 80 km long. | Show the whole route as a 2D polyline. Load only a bounded section around the 3D camera. Run progress and saved positions in exercise-wide coordinates. |
| The original G0 gate requires an early viewer and offline build check. | Prove the native viewer on an actual team laptop. Use Docker for headless execution. Record the OS, hardware, launch command and observed result. |
| ConOps separates Plan, Simulate and Analyse. | Use one scenario identity throughout Edit, Run and Review. During Stage 1, only Open and Preview need to work. |

## Implementation order

1. **Pin a baseline.** Build the current repo, capture one working launch path and preserve existing save fixtures. Add a minimal headless command if missing. Keep windowing dependencies out of its startup path.
2. **Ship an offline atlas.** Use a pinned Natural Earth regional extract for country outlines, water and labels. The overview should include Ukraine, Poland, Slovakia, Hungary, Romania, Moldova, Belarus and Russia. Show a dated, attributed cartographic view. Record the source's boundary convention in the layer panel. For geographic relief, preprocess an attributed regional Copernicus DEM overview once, retaining no-data masks and source metadata. Bundle the derived low-resolution asset after verifying redistribution terms. Choose a documented overview resolution appropriate to laptop memory. Never label a resampled overview with the native sampling interval alone.
3. **Define two asset types.** An atlas pack stores the map projection, bounds, attribution, acquisition/version and asset hashes. An exercise pack stores a synthetic height field, roads, object IDs and metric coordinates. Give each an independent loader. “Open Ridge Road” loads the bundled exercise by ID. Atlas clicks are for exploring the atlas. A saved exercise contains no transformation to a geographic site.
4. **Create an orientation fixture.** Author an asymmetric hill, a low valley and three named landmarks in a small synthetic exercise tile. Define local x as east, y as north and z as up, all in metres. Use the same height samples for the editor and the physics scene. Test the orientation and height scale against known values before adding visual detail.
5. **Connect both views.** Use one world snapshot for feature IDs, selection, frame of reference and ticks. Project it into the 2D canvas and the MuJoCo view. A kinematic inspection vehicle following a short authored path is sufficient for this gate. Separate camera updates from simulation time. Show pause, step and reset.
6. **Expose a reproducible launch.** Provide desktop launch and headless smoke commands in the existing README. Record the pinned model, fixture and asset versions. Bundle all runtime assets required by the default demo. Show an actionable error if an asset is corrupt.

Dataset references: [Natural Earth downloads](https://www.naturalearthdata.com/downloads/) · [Copernicus DEM collection and product description](https://doi.org/10.5270/esa-c5d3d65). Copernicus supplies a surface model that can include vegetation and structures. Give the overview an acquisition/version label so users can judge its age.

## Acceptance and handoff

| Test | Observable pass condition |
| --- | --- |
| Fresh offline launch | With networking disabled and the demo installed, both atlas and exercise open. Measure cached startup on the test laptop against the original 30-second MAP-002 target. |
| View agreement | The same landmark is selected in both views. Its elevation agrees with the fixture within one stored height increment. Valley and hill appear on the expected sides. |
| Independent simulation | Run 100 ticks in the UI and CLI with identical inputs. The canonical vehicle ID, route progress and tick agree. |
| Viewer fallback | On a host lacking a working 3D backend, the app explains the failure and still runs 2D/headless. Mark native 3D as verified only on hosts where the live test passed. |
| Offline data integrity | Remove one asset from a copy of the pack. The app names the missing asset and the available remedy without modifying the installed original. |

**Pass to Stage 2:** working entry points, versioned atlas and exercise manifests, one orientation fixture, test output, measured laptop startup and viewer status. The map, a moving vehicle and a working offline build are the first runnable milestone.
