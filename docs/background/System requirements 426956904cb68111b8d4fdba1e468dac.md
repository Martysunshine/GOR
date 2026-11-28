# System requirements

**Version 1.0, 28 Nov 2026.** Supersedes drafts v0.1 to v0.3. IDs are stable from the drafts; gaps are deliberate removals. **Form:** EARS sentences, one requirement each, shall for requirements. **Tiers:** M = MVP, in the hackathon demo. S = stretch, only after every M item at the chosen cut line is demonstrable. F = future. **G** = the gate (G0 to G7) at which the requirement is delivered; gates group into cut lines in the architecture page: CL1 Core demo (G0 to G3), CL2 Design loop (G4 to G5), CL3 Integrated (G6), G7 freeze. **Numbers:** every threshold is a proposal for Seb to confirm, not a measurement. **Verification:** T test, A analysis, I inspection, D demonstration. The M tier is sized for roughly a day; if the hackathon is shorter, build to the last complete cut line.

## 1. Scope

The Bullet Proof simulation, design and optimisation tool as described in the ConOps. Excludes deception and spoofing jamming (DRFM, range gate and velocity gate pull-off, protocol and GNSS spoofing), real hardware control, networking between users, and real vendor data. Licence review is deferred at Seb's instruction.

## 2. Reference documents

Wireless Telegraphy Act 2006 s.68. Adamy, JED 1996 ([Free Library](https://www.thefreelibrary.com/Jamming+technique+-+burn-through.-a018583640)). Warrington, JED 2022 ([JED](https://www.jedonline.com/2022/08/17/jamming-efficacy-of-communications-links/)). pymoo NSGA-II ([docs](https://pymoo.org/algorithms/moo/nsga2.html)) and NSGA-III ([docs](https://pymoo.org/algorithms/moo/nsga3.html)). MORA v2.5.

## 3. Terms

Victim receiver: the receiver a jammer attacks. Link state: up, degraded or down. P(protect): fraction of Monte Carlo trials in which no drone reaches the standoff radius of the protected asset in a mission-capable state. Breaking level: the first campaign level whose pass threshold a layout fails. Role: planning label on an antenna.

## 4. Terrain and map (MAP)

| ID | Tier | G | Requirement | Ver |
| --- | --- | --- | --- | --- |
| MAP-001 | M | G0 | When the user enters a latitude, longitude and extent, the system shall load elevation for that extent and display it. Default extent 5 km by 5 km; maximum 20 km by 20 km. | D |
| MAP-002 | M | G0 | The system shall load terrain for a previously cached region within 30 s and without a network connection. | T |
| MAP-003 | M | G0 | The system shall use Copernicus GLO-30 elevation as its terrain source. | I |
| MAP-004 | M | G1 | The system shall state the horizontal resolution of the loaded terrain on screen. | I |
| MAP-005 | M | G0 | The system shall use one terrain dataset as the source for both the RF line-of-sight calculation and the MuJoCo height field, with any downsampling for physics documented. | A |
| MAP-006 | S | stretch | Where road data are available, the system shall display roads and let a convoy route snap to a road. | D |
| MAP-007 | S | stretch | Where building and land-cover data are available, the system shall apply a clutter loss to links through them and list the classes used. | T |
| MAP-008 | S | stretch | Where power-station data are available for the extent, the system shall import them as power sources. | D |

## 5. Views and interaction (VIEW, UI)

| ID | Tier | G | Requirement | Ver |
| --- | --- | --- | --- | --- |
| VIEW-001 | M | G1 | When the user toggles between 2D map and 3D, the system shall switch within 1 s and preserve camera centre, selection and active layers. The 3D view is the MuJoCo viewer. | D |
| VIEW-002 | M | G1 | The system shall provide overlay layers for J/S heatmap per drone link, radio line of sight, antenna patterns, drone tracks, link state and power connections, each with adjustable opacity. | D |
| VIEW-003 | M | G1 | When the user drags a node in either view, the system shall update the J/S heatmap within 1 s for a 5 km by 5 km extent. | T |
| VIEW-004 | M | G4 | The system shall show a Pareto plot linked to the map, so selecting a point displays its layout. | D |
| VIEW-005 | S | stretch | The system shall provide a time scrubber to replay a recorded run. | D |
| UI-001 | M | G3 | The system shall provide a per-antenna parameter panel for each node that validates each entry and states the reason for any rejection. | T |
| UI-002 | M | G1 | The system shall save and load a complete scenario (terrain reference, nodes, antennas, power sources, drones, levels, constraints, seeds) as a human-readable file. | T |
| UI-003 | M | G4 | The system shall export a report listing layout, assumptions, model versions, seeds and metrics. | I |
| UI-004 | M | G1 | The system shall show powers in dBm or W, ratios in dB, frequencies in MHz or GHz, with the unit always visible. | I |
| UI-005 | S | stretch | The system shall provide undo and redo for placement and parameter edits. | D |

## 6. Protected assets and missions (AST, MIS)

| ID | Tier | G | Requirement | Ver |
| --- | --- | --- | --- | --- |
| AST-001 | M | G2 | The system shall let the user define a protected asset as a point or area with a standoff radius. | D |
| AST-002 | M | G5 | The system shall let the user define a convoy as a polyline route with speed and vehicle count. | D |
| AST-003 | S | stretch | The system shall let the user define blue receivers (own radios, GNSS) with a maximum tolerated J/S and report where jamming exceeds it. | T |
| AST-004 | S | stretch | The system shall let the user assign priority weights to several protected locations. | D |
| AST-005 | S | stretch | The system shall allow a power station to be designated a protected asset. | D |
| MIS-001 | M | G2 | The system shall evaluate a site-defence mission and report P(protect) with a confidence interval. | T |
| MIS-002 | M | G5 | The system shall evaluate a convoy mission and report the route segments where P(protect) falls below a user-set threshold. | T |
| MIS-003 | S | stretch | Where an escort node is defined, the system shall move it with the convoy at a stated offset. | D |
| MIS-004 | S | stretch | The system shall allow nodes to be switched on and off on a schedule. | T |
| MIS-005 | M | G5 | The system shall run site-defence and convoy missions under the same level definitions. | T |

## 7. Jamming nodes and antennas (JAM)

A node carries N antennas. Each antenna is configured independently and plays its own role.

| ID | Tier | G | Requirement | Ver |
| --- | --- | --- | --- | --- |
| JAM-001 | M | G1 | The system shall represent a node by position, height above ground, platform type, power source, power budget, endurance and a list of N antennas, where N is set per node (default 4, minimum 1, cap configurable, proposed default cap 8). | I |
| JAM-002 | M | G3 | The system shall represent each antenna independently by antenna type (omni, sector, directional), gain in dBi, power range (minimum and maximum in W), waveform, jamming strategy, maximum bandwidth, frequency range, beamwidths, and boresight azimuth and tilt. | I |
| JAM-003 | M | G3 | The system shall allow antennas on one node to differ in type, waveform, band and strategy, and shall run exactly one strategy on each antenna at a time. | T |
| JAM-004 | M | G3 | If an antenna's power, bandwidth or frequency exceeds its stated limits, then the system shall reject the configuration and state which limit failed. | T |
| JAM-005 | M | G3 | The system shall give each node a power budget, set per node, and shall reject any configuration whose summed antenna power draw exceeds it. | T |
| JAM-006 | M | G3 | The system shall provide at least three generic node archetypes, each labelled generic and containing no vendor or classified data. | I |
| JAM-007 | S | stretch | The system shall support follower (responsive), pulse or gated, and comb strategies. | T |
| JAM-008 | S | stretch | Where a follower strategy is used, the system shall model detection and reaction delay and treat the strategy as ineffective against a hop whose dwell is shorter than that delay. | T |
| JAM-009 | M | G3 | The system shall let the user assign each antenna a role from: deny command link, deny video link, deny navigation, deny mesh link, or unassigned, and shall report coverage per role. | D |
| JAM-010 | M | G3 | The system shall document that a role is a planning label and does not alter the physics, which depend on band, waveform, strategy, power and gain. | I |
| JAM-011 | S | stretch | The system shall treat the number of antennas per node and each antenna's role as optimiser decision variables within user limits. | T |
| JAM-012 | M | G1 | The system shall evaluate every antenna on every node as a separate emitter and sum the in-band contributions at each victim receiver in linear power. | T |

## 8. Power (PWR)

Nodes need power. Sources are power stations in the map, generators the player places, and batteries.

| ID | Tier | G | Requirement | Ver |
| --- | --- | --- | --- | --- |
| PWR-001 | M | G3 | The system shall compute a node's power draw from its antennas' radiated power, a configurable amplifier efficiency per antenna and a configurable node overhead. | T |
| PWR-002 | M | G3 | The system shall let a scenario define power stations at locations in the map with a capacity, and shall display them. | D |
| PWR-003 | M | G3 | The system shall let the player place generators, each with capacity, endurance (fuel) and cost. | D |
| PWR-004 | M | G3 | The system shall require each node to be supplied by a power station connection, a generator or a battery, shall reject a node whose supply cannot cover its draw, and shall show the unmet draw. | T |
| PWR-005 | M | G3 | The system shall model a connection to a power station as a cable run up to a configurable maximum length with a configurable cost per unit length. | T |
| PWR-006 | M | G3 | The system shall compute node endurance from supply and draw and compare it with the mission duration. | T |
| PWR-007 | M | G4 | The system shall offer power feasibility as an optimiser constraint and power and logistics burden as an objective. | T |
| PWR-008 | S | stretch | If a power source is lost or switched off, then the system shall take dependent nodes dark and re-evaluate coverage. | T |
| PWR-009 | S | stretch | The system shall give generators a configurable detectability signature that feeds the detectability objective. | A |

## 9. Vehicles and platforms (VEH)

MuJoCo is the 3D world and physics base so other autonomous vehicle types can be added later.

| ID | Tier | G | Requirement | Ver |
| --- | --- | --- | --- | --- |
| VEH-001 | M | G0 | The system shall instantiate every moving entity (drones and convoy vehicles) as a MuJoCo body from a platform registry entry holding its MJCF model, controller, parameters and the RF links it depends on. | I |
| VEH-002 | M | G2 | The registry shall include one aerial platform class with a simplified flight controller, not full rotor dynamics, and one ground platform class for convoy vehicles. | D |
| VEH-003 | F | future | A new platform type (ground robot, fixed-wing, surface vessel) shall be addable as a registry entry without changing the core. | I |
| VEH-004 | M | G2 | The system shall let any platform declare RF links it depends on, using the same link model for drones, convoy vehicles and later platform types. | I |

## 10. Environment and delivery (ENV)

| ID | Tier | G | Requirement | Ver |
| --- | --- | --- | --- | --- |
| ENV-001 | M | G0 | The repository shall provide a container image that builds the project and runs the tests, the headless simulation, the optimiser and the benchmarks on Linux, macOS and Windows hosts. | D |
| ENV-002 | M | G0 | The project shall document and verify, on each team laptop operating system, a working path to display the MuJoCo viewer, before gate G1. | D |
| ENV-003 | M | G0 | The system shall build and start from a clean checkout with one documented command per supported path. | D |

## 11. Drone threats (THR)

| ID | Tier | G | Requirement | Ver |
| --- | --- | --- | --- | --- |
| THR-001 | M | G2 | The system shall represent a drone profile by airframe (speed, altitude, endurance), autonomy level A0 to A6, a list of RF links it depends on (command, video, navigation, mesh; each with band, bandwidth, modulation class, EIRP, receiver sensitivity, required J/S and processing gain), count, spawn point and approach. | I |
| THR-002 | M | G2 | The system shall provide generic drone archetypes for autonomy levels A0 to A6 as defined in the ConOps, including an RF-immune fibre-optic drone (A5). | I |
| THR-003 | M | G2 | When a link that a drone depends on becomes down, the system shall apply the profile's response for that link from hover, return to launch point, land, crash, continue on inertial or visual navigation to the last waypoint, or continue autonomously to the target. | T |
| THR-004 | M | G2 | The system shall not report an RF-immune drone as neutralised by jamming and shall report that residual separately. | T |
| THR-005 | M | G2 | The system shall let a user define a new drone profile through a file or the editor. | D |
| THR-006 | M | G2 | The system shall randomise drone timing, direction and count from a seed so a trial is repeatable. | T |
| THR-007 | S | stretch | Where a drone is adaptive, the system shall change channel or mode after a configurable time under jamming. | T |
| THR-008 | M | G2 | The system shall provide a wave director that spawns drones in timed waves of configurable size, autonomy mix, bearings and spacing. | T |
| THR-009 | M | G2 | The system shall provide at least five ordered levels of rising difficulty (ConOps table), three of them by G2. | D |
| THR-010 | M | G2 | The system shall define each level wholly in a data file so adding a level needs no code change. | I |
| THR-011 | M | G2 | The system shall provide a Sandbox mode with every difficulty knob editable and a Campaign mode with a fixed level order. | D |
| THR-012 | M | G2 | The system shall expose per wave: count, simultaneity, spacing, autonomy mix, number of bearings, altitude, terrain masking, link types, speed and adaptiveness. | I |
| THR-013 | M | G2 | When a level ends, the system shall report leakage, the number and autonomy level of drones reaching the standoff radius, self-interference and nodes used. | T |
| THR-014 | M | G4 | The system shall evaluate a saved layout against every level and report its breaking level. | T |
| THR-015 | M | G2 | The system shall report separately the leakage that RF jamming cannot address (A3 to A5) and not count it as jamming performance. | T |
| THR-016 | S | stretch | The system shall unlock a level only after the previous level's pass threshold is met. | D |
| THR-017 | S | stretch | Where a drone has terrain masking, the system shall route it along low ground that minimises line of sight to known jammer coverage. | T |
| THR-018 | S | stretch | The system shall let an adaptive drone route around observed coverage in later waves. | T |
| THR-019 | F | future | The system shall adapt drone behaviour to the defender's layout by learning across runs. (Delivered through RL, section 20.) |  |

## 12. RF effect engine (RF)

| ID | Tier | G | Requirement | Ver |
| --- | --- | --- | --- | --- |
| RF-001 | M | G1 | For each jammer antenna and victim receiver, the system shall determine line of sight from the terrain and compute path loss using free-space loss on clear paths and a stated diffraction approximation on obstructed paths. | T |
| RF-002 | M | G1 | The system shall compute J/S at a victim receiver in dB from jammer power, jammer gain toward the receiver, wanted-signal power, transmitter gain, both path losses and the receiver's gain toward each source. | T |
| RF-003 | M | G3 | The system shall reduce effective jamming power for any jamming bandwidth that exceeds the receiver bandwidth in proportion to the bandwidth ratio, and treat sweep and pulse strategies by their time-in-band fraction. | T |
| RF-004 | M | G2 | The system shall raise the required J/S for spread-spectrum links by their processing gain. | T |
| RF-005 | M | G2 | The system shall evaluate link state at each RF step from the actual current distances, so a drone approaching its transmitter recovers its link (burn-through). | T |
| RF-006 | M | G2 | The system shall map link state to a probability using a soft threshold with a configurable width in dB. | T |
| RF-007 | M | G1 | The system shall compute a J/S heatmap for one node set, one drone link and a 5 km by 5 km extent at 30 m cells within 2 s on a laptop CPU. | T |
| RF-008 | M | G1 | The system shall display a model card listing propagation model, frequency used, resolution, clutter treatment and known limits for any displayed result. | I |
| RF-009 | M | G1 | The system shall give identical results for identical scenario, seed and software version. | T |
| RF-010 | S | stretch | The system shall support an irregular-terrain propagation model and compare one scenario against an external reference, reporting the mean absolute difference in dB. | A |
| RF-011 | S | stretch | The system shall apply first-order weather modifiers to path loss and list them on the model card. | A |
| RF-012 | S | stretch | The system shall model detection of drone emitters by node receivers using the same path-loss engine. | T |

## 13. Simulation and optimisation (SIM, OPT)

| ID | Tier | G | Requirement | Ver |
| --- | --- | --- | --- | --- |
| SIM-001 | M | G0 | The system shall run the simulation core headless, with no dependency on the user interface. | I |
| SIM-002 | M | G2 | The system shall run the physics step and the RF step at independent, configurable rates. | T |
| SIM-003 | M | G0 | The system shall present the 3D view and run platform physics through MuJoCo. | D |
| SIM-004 | M | G2 | The system shall run N Monte Carlo trials with distinct seeds and report P(protect) with a confidence interval. | T |
| SIM-005 | M | G2 | The system shall record a run so it can be replayed identically. | T |
| OPT-001 | M | G4 | The system shall let the user set constraints: allowed regions, exclusion zones, maximum node count, antennas per node, minimum separation, maximum height, power sources and endurance, and road access. | D |
| OPT-002 | M | G4 | The system shall let the user choose at least three objectives from: leakage (1 minus P(protect)), breaking level, node count or cost, self-interference, detectability, power and logistics burden. | D |
| OPT-003 | M | G4 | The system shall run a multi-objective evolutionary search and return non-dominated layouts, each a complete layout including every antenna configuration and power source. | T |
| OPT-004 | M | G4 | The system shall evaluate every candidate with the same simulation engine and the same level set, without a surrogate model. | I |
| OPT-006 | M | G4 | The system shall present tradeoffs as the change in each objective relative to a user-selected baseline layout, in plain words and numbers. | D |
| OPT-007 | S | stretch | The system shall stream the Pareto set as it evolves and let the user lock chosen nodes and re-optimise the rest. | D |
| OPT-008 | S | stretch | The system shall report which single parameter change would alter the ranking of the top two layouts. | A |
| OPT-009 | F | future | The system shall support surrogate-assisted optimisation. |  |
| OPT-010 | M | G4 | The system shall offer breaking level and worst-case outcome across levels as objectives, to guard against overfitting to one threat set. | T |

## 14. Autonomy and vendors (AUT)

| ID | Tier | G | Requirement | Ver |
| --- | --- | --- | --- | --- |
| AUT-001 | M | G6 | The system shall define a vendor-neutral capability descriptor for a jamming system: antennas, bands, power, waveforms, slew time, control latency and status. | I |
| AUT-002 | M | G6 | The system shall include two simulated vendor systems whose native configuration formats, units and latencies differ, both exposed through the descriptor. | D |
| AUT-003 | M | G6 | The system shall require operator confirmation before any autonomous allocation is applied. | T |
| AUT-004 | S | stretch | When a drone wave is detected, the system shall propose an allocation across vendor systems within 5 s and show its rationale. | D |
| AUT-005 | S | stretch | The system shall let the operator edit a proposal before confirming and log the decision. | D |
| AUT-006 | F | future | The system shall control real hardware. (Excluded; see LEG-001.) |  |
| AUT-007 | S | stretch | The allocator shall assign roles and strategies per antenna across vendor systems, treating the antenna as the unit of allocation. | D |

## 15. Non-functional and legal (NFR, LEG)

| ID | Tier | G | Requirement | Ver |
| --- | --- | --- | --- | --- |
| NFR-001 | M | G0 | The system shall run on a single laptop CPU with no GPU requirement and no network once the region is cached. | D |
| NFR-003 | M | G4 | The system shall record and report, from a benchmark, the time to evaluate one layout against one level. | T |
| LEG-001 | M | G0 | The system shall contain no interface that can drive an RF transmitter. | I |
| LEG-002 | M | G3 | The system shall use only open or generic parameters and label each library entry generic. | I |
| LEG-003 | M | G1 | The system shall display a banner stating results are indicative and not validated for operational planning. | I |
| LEG-004 | M | G4 | The system shall record a software and data version in every report. | I |

## 16. Product stretch: Steam and consented data (PRD, DAT)

Nothing here is in the hackathon scope. Nothing is uploaded in the hackathon build.

| ID | Tier | G | Requirement | Ver |
| --- | --- | --- | --- | --- |
| PRD-001 | F | future | The system shall be distributable as a Steam title, Windows first. | I |
| PRD-002 | F | future | The system shall provide a tutorial, campaign progress saving and settings suited to a retail game. | D |
| PRD-003 | S | stretch | The system shall provide a Game mode (levels, scoring, progression) and a Planner mode (full constraints, optimiser, reports) as two front ends over one core. | I |
| DAT-001 | S | stretch | Where the player has opted in, the system shall upload a result record of layout, level, outcome, seeds, and software and data versions. | T |
| DAT-002 | S | stretch | The system shall keep upload off by default, require explicit opt-in, allow revocation, and leave play unaffected when off or offline. | T |
| DAT-003 | S | stretch | The system shall coarsen the location in an uploaded record to a configurable grid (proposed default 10 km) before it leaves the machine. | T |
| DAT-004 | S | stretch | The system shall key records to a random install identifier the player can reset and store no account, IP or hardware identifier in the dataset. | I |
| DAT-005 | S | stretch | The system shall let a player delete all of their uploaded records. | T |
| DAT-006 | S | stretch | The system shall label every record and export as simulation-derived and carry the model version. | I |
| DAT-007 | F | future | The system shall support aggregate analysis of the dataset. |  |

## 17. Decisions and open items

**Closed by Seb, 28 Nov 2026.**

| ID | Decision |
| --- | --- |
| T1 | Hackathon: unnamed, today; do not worry about it. Duration unknown, handled by cut lines |
| T2 | Demo hardware: laptops only, multi-platform, rely on Docker |
| D1 | MuJoCo is the 3D interface and the physics base from the start, extensible to other autonomous vehicles |
| D2 | One Rust binary with the MuJoCo viewer (egui panels; egui also draws the 2D map, see architecture) |
| D3 | Rust |
| T3 | A bullet is a drone, parameterised or in levels |
| T4 | Node power budget is parameterised; power stations exist in the map; the player can place generators |
| Licences | Not now (OSM, imagery, the Rust wrapper, attribution wording, Steam content rules) |

**Open.**

| ID | Item | Default | Needed by |
| --- | --- | --- | --- |
| H1 | Hackathon duration in hours (sets the cut line) | plan by cut lines | now |
| H2 | Operating systems of the team laptops (decides the viewer path) | prove on each at G0 | G0 |
| V1 | Can a J/S heatmap be drawn in the MuJoCo viewer, and do egui panels run in it | egui 2D map as fallback | G0 |
| T5 | Required J/S per modulation class | 0 dB unspread digital, about 10 dB analog, plus processing gain; ranges | reviewer, after the event |
| T9 | Pass threshold per level | P(protect) 0.9 or better (proposal) | G2 |
| T10 | Review of the A0 to A6 ladder and level mix by a drone practitioner | after the event | before any real use |
| T11 | Waveform list; node antenna cap | cap 8, list from the reviewer | G3 |
| T8 | External reference tool for RF-010 | optional | stretch |
| L1, L2, L3 | Legal review, location policy, demand test for the Steam stretch | after the hackathon | before release |

## 18. Verification matrix (key items)

| Test | Reqs | Method and oracle | Pass |
| --- | --- | --- | --- |
| V-1 Comms J/S (Adamy, JED 1996) | RF-002 | Jammer 100 W (+50 dBm), 10 dB gain, 30 km from the receiver; wanted 1 W (+30 dBm), 3 dB gain; receiver gain 3 dB toward both; required J/S 10 dB. Source states 4.5 km; unrounded arithmetic gives about 4.2 km (20 log Ds = 12.54 dB). | within 10 percent of 4.5 km |
| V-2 Free-space J/S | RF-001, RF-002 | VHF 60 MHz, wanted 10 W ERP at 10 km, jammer 500 W ERP at 30 km, free-space loss 32.44 + 20 log f(MHz) + 20 log d(km). Hand arithmetic: signal -48.0 dBm, jammer -40.5 dBm, J/S +7.5 dB. Source is a blog (low authority); the arithmetic was re-derived. | within 0.1 dB |
| V-3 Two-ray (Warrington, JED 2022) | RF-001 | L = 120 + 40 log d - 20 log ht - 20 log hr (km, m; 30 to 1000 MHz; flat earth). Paper gives loss 131.02 dB and J/S +3.06 dB. | within 0.1 dB |
| V-4 Burn-through | RF-005 | scripted drone approaches its transmitter; link flips at the analytic distance | within one RF step |
| V-5 Strategy factors | RF-003 | barrage over twice the receiver bandwidth lowers effective J by 3 dB; sweep over ten times the bandwidth gives 0.1 time-in-band | exact |
| V-6 Determinism | RF-009, SIM-005 | same scenario and seed twice, compare byte for byte | identical |
| V-7 Immune drone | THR-004 | A5 drone under maximum jamming | reported as not neutralised |
| V-8 Pareto sanity | OPT-003 | returned layouts mutually non-dominated, recomputed independently | none dominated |
| V-9 Demo script | all M at the cut line | the DRM-0500 run twice from a clean checkout, offline | completes |
| V-10 Power feasibility | PWR-004 | a node whose draw exceeds its supply is rejected and the unmet draw shown | rejected, figure correct |
| V-11 Multiple antennas | JAM-012 | two identical co-located antennas on the same band | J rises 3 dB over one |
| V-12 Container | ENV-001 | tests, headless sim and optimiser run in the container on each host OS | pass |

## 19. Traceability

Each requirement carries its gate; ConOps threads are DRM-0100 to DRM-0710. Excluded deliberately: deception and spoofing jamming, hardware control, multi-user, real vendor data, GPU requirement for the demo. Status: final v1.0, 28 Nov 2026; section 20 (learning environment) added the same day.

## 20. Learning environment (RL): two teams and PufferLib compatibility

Added 28 Nov 2026 at Seb's request: attack and defence strategies can be played by both teams, and RL models can be trained on top, compatible with PufferLib ([puffer.ai](http://puffer.ai)). The M rows are thin interface hooks that shape the core; training itself is S or F. THR-019 (drones that learn) is now delivered through this section. Design basis is architecture section 9.

| ID | Tier | G | Requirement | Ver |
| --- | --- | --- | --- | --- |
| RL-001 | M | G4 | The system shall expose an environment interface with reset(seed, config) and step(actions) that return observations, rewards, terminal flags and truncation flags as fixed-size numeric arrays. | T |
| RL-002 | M | G4 | The interface shall write observations, rewards and terminal flags into caller-supplied buffers and shall not allocate memory during step. | I |
| RL-003 | M | G4 | The interface shall be available through a C ABI so it can be bound from Python, and a Gymnasium or PettingZoo style wrapper shall be buildable without changing the core. | I |
| RL-004 | M | G4 | The interface shall provide two teams, blue (defence) and red (attack), each with its own observation and action specification, with both teams' actions applied simultaneously in each step. | T |
| RL-005 | M | G4 | Blue actions per antenna shall include on or off, strategy, band, power level and pointing, within the antenna's stated limits. | T |
| RL-006 | M | G4 | Red actions per wave shall include drone mix, spawn bearing and time, route choice and adaptation, within a red budget in which each autonomy level has a cost. | T |
| RL-007 | M | G4 | The system shall provide a full-state observation mode. | T |
| RL-008 | M | G4 | The system shall read the reward from a configuration file as weighted terms (protect, leakage, cost, self-interference, energy) with a zero-sum default between teams. | T |
| RL-009 | M | G4 | The system shall run many independent environment instances in one process with no shared mutable state. | T |
| RL-010 | S | G8 | The system shall provide a partial-observation mode in which blue sees only what node receivers detect. | T |
| RL-011 | S | G8 | The system shall provide a fast fidelity tier (kinematic drones, coarse RF rate) and a full tier (MuJoCo), and shall report the difference in outcome between them on a fixed scenario set. | A |
| RL-012 | S | G8 | The system shall provide a build-phase environment in which blue places nodes, sets antennas and connects power sequentially before a wave is played. | D |
| RL-013 | S | G8 | The system shall provide a self-play harness with scripted baselines (the wave director, the optimiser's Pareto layouts as fixed opponents, and random) and an opponent pool of earlier policies. | D |
| RL-014 | S | G8 | The system shall register the environment with PufferLib and train a blue policy on levels L1 to L3 that beats a random baseline on held-out seeds. | D |
| RL-015 | M | G4 | The system shall record and report environment steps per second per core, on both fidelity tiers once they exist. | T |
| RL-016 | S | G8 | The system shall evaluate trained policies by breaking level and P(protect) on held-out seeds and levels, against scripted opponents and against each other. | T |
| RL-017 | F | future | The system shall port the hot path to native C for million-step-per-second training. |  |
| NFR-004 | M | G4 | The system shall give identical environment trajectories for identical seed, configuration and actions (RF-009 extended to the learning interface). | T |

**Additional tests.**

| Test | Reqs | Method | Pass |
| --- | --- | --- | --- |
| V-13 Interface conformance | RL-001, RL-002 | run a random policy for a fixed number of steps; check array shapes, no NaN or out-of-range values, no allocation in step | passes |
| V-14 Two-team smoke | RL-004, RL-006 | scripted blue against scripted red on L1 to L3 with budgets enforced | red cannot exceed budget; outcome logged |
| V-15 Determinism under vectorisation | RL-009, NFR-004 | N instances with distinct seeds, run twice | identical per instance |
| V-16 Learning smoke (stretch) | RL-014 | short training run on L1 | beats random on held-out seeds |

**Open items.** P1: action granularity for blue runtime control (per antenna per step versus per node with presets). P2: reward weights and the red budget scale. P3: steps-per-second goal, set after the first benchmark. P4: whether to build the PufferLib native C path or stay on the Gymnasium and PettingZoo wrapper, decided after RL-015 and V-16.
**Risk.** Learned red policies encode how to defeat defences. Keep drone and RF parameters generic and do not publish trained red policies tied to real locations (assessment R14).