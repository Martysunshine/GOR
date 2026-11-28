# Concept of Operations (ConOps)

**Version 1.0, 28 Nov 2026.** What Bullet Proof does and how it is used, never how it is built. Architecture is on the Logical decomposition page; requirements trace to the thread labels below (DRM-xxxx). Supersedes drafts v0.1 to v0.3.

## 1.0 Introduction

**1.1 Purpose.** Let an EW planner design a defensive jamming layout on real terrain, power it, test it against waves of drones and against missions, and understand the tradeoffs. **Boundaries.** Simulation only: no transmission, no connection to real emitters. Deception and spoofing (DRFM, range and velocity gate pull-off, protocol and GNSS spoofing) are out of scope by Seb's instruction.

**1.2 Terms.**

- **Protected asset** (the tower): a point or area to defend, or a convoy moving along a route. A power station can be one.
- **Threat profile** (the bullet): an autonomous or remotely piloted aerial system (a drone). Threats are parameterised, or arranged as waves in levels of rising difficulty. Jamming never touches the airframe, only the RF links the drone depends on (command, video, navigation, mesh), so the drone's autonomy level is the main difficulty lever.
- **Node:** one jamming site carrying N antennas (typically four, set per node). Each antenna has its own type, power range, waveform, gain and jamming strategy, and its own role.
- **Role:** the link class an antenna is assigned to deny (command, video, navigation, mesh) or unassigned. A planning label; the physics depend on band, waveform, strategy, power and gain.
- **Power source:** a power station in the map, a generator the player places, or a battery.
- **J/S:** jammer-to-signal power ratio at the victim receiver, in dB. **Burn-through:** the link survives because the wanted signal at the receiver exceeds the jamming ([Adamy, JED](https://www.thefreelibrary.com/Jamming+technique+-+burn-through.-a018583640)).

## 2.0 Documents

Binding: hackathon rules (unknown), Wireless Telegraphy Act 2006 section 68. Reference: Adamy, JED 1996; Warrington, JED 2022 ([JED](https://www.jedonline.com/2022/08/17/jamming-efficacy-of-communications-links/)); MORA v2.5. Licence review is deferred at Seb's instruction.

## 3.0 The envisioned system

**3.1 Needs and objectives.** See the assessment, section 3.

**3.2 Actors.**

| Actor | Role | Responsible for |
| --- | --- | --- |
| Planner | designs layouts, sets constraints, runs sims, reads tradeoffs | choosing a layout; accepting model limits |
| Operator (autonomy demo) | confirms or edits an engagement proposal | the go decision; always human |
| Scenario author | defines drone profiles, levels, missions | realism of the threat set |
| Reviewer (EW and drone expert) | checks models and parameters | signing off assumptions (after the hackathon) |
| System | simulates, optimises, reports | correctness of the maths |

**3.3 Interfaces.**

| Interface | What crosses | Direction | Notes |
| --- | --- | --- | --- |
| Terrain source | elevation grid for the extent | in | Copernicus GLO-30, cached offline |
| Scenario files | nodes, antennas, power sources, drones, levels, seeds | in and out | human-readable, versioned |
| Platform registry | vehicle models and their links | in | lets other vehicle types be added later |
| Report export | layout, assumptions, metrics | out | text and tables |
| Simulated vendor systems | native configs and status | both | two fictional vendors |

**3.4 Modes.** The view (2D map or 3D) is independent of the mode. The 3D view is the MuJoCo viewer.

| Mode | Entry | What runs | Exit |
| --- | --- | --- | --- |
| Plan | start, or after Analyse | placement, parameters, power, live J/S map | run, optimise |
| Simulate (Sandbox) | run pressed | drone motion, link states, outcomes, every difficulty knob editable | run ends |
| Campaign | menu | levels in order, scoring, next level | pass or fail, back to Plan |
| Optimise | optimise pressed | headless evaluations, Pareto set grows | stop or budget reached |
| Analyse | after a run | metrics, replay, tradeoffs, breaking level | back to Plan |
| Autonomy demo | enabled | detection, proposal across vendors, confirm | operator decision |

**3.5 Capabilities.**

| Capability | Actor | Supporting activity |
| --- | --- | --- |
| Load a site from lat/long | Planner | terrain fetch or cache, resampling |
| Switch 2D map and 3D | Planner | same scene, two views |
| Place and configure nodes with N antennas | Planner | per-antenna panel with validation |
| Power the layout | Planner | map power stations, generators, batteries, unmet draw shown |
| Define drones and levels | Scenario author | profile and level editor (levels are data files) |
| See the effect | Planner | J/S heatmaps, link states, line of sight |
| Run Monte Carlo and find the breaking level | Planner | headless trials, campaign sweep |
| Optimise under constraints | Planner | multi-objective search, Pareto view |
| Defend a convoy | Planner | route, exposure windows |
| Press go across vendors | Operator | allocation per antenna across simulated vendors |

**3.6 Jamming model.** Each antenna runs exactly one strategy. MVP: spot, barrage, sweep. Stretch: follower (listens, detects the channel in real time and fires a spot jammer there; the primary counter to fast frequency hopping), pulse or gated noise, comb (evenly spaced tones against multi-carrier signals). Descriptions are from Seb's brief. Example node (generic, illustrative): omni spot on the command band; directional sweep on the video band; sector barrage on the navigation band; and a follower aimed at hoppers.

**3.7 Drone model.** Autonomy ladder (my design, generic, for review by a drone practitioner after the hackathon):

| Level | Description | What jamming can do |
| --- | --- | --- |
| A0 | remotely piloted, analog video, fixed channel | cut command and video |
| A1 | remotely piloted, digital link, spreading or hopping | needs more J/S, wider or follower coverage |
| A2 | GNSS waypoint flight, link for supervision | deny navigation and link |
| A3 | inertial or visual navigation, continues after link loss | stops the link, not the mission |
| A4 | autonomous terminal homing after link loss | must act early |
| A5 | fibre-optic tether, no RF link | unaffected; reported as residual |
| A6 | coordinated swarm, mesh plus A2 to A4 members | attack the mesh and members |
| A5 is real: fibre-optic FPVs have no radio link to jam ([Atlantic Council](https://www.atlanticcouncil.org/blogs/ukrainealert/fiber-optics-drones-have-emerged-as-critical-kit-for-both-russia-and-ukraine/)). The other rungs are a modelling ladder, not a catalogue. |  |  |

**Campaign levels (draft).** Each level is a data file of waves.

| Level | Name | Mix | Tests |
| --- | --- | --- | --- |
| L1 | Scouts | 1 to 2 A0, one bearing | basic coverage, burn-through |
| L2 | Pair | about 4 A0 and A1, two bearings | required J/S, bandwidth |
| L3 | Hoppers | A1 with hopping | strategy choice |
| L4 | Navigators | A2 GNSS drones | navigation-band denial |
| L5 | Low flyers | A0 to A2 using terrain masking | line of sight, node siting |
| L6 | Self-reliant | A3 and A4 | the honest limit of jamming |
| L7 | Wire | A5 mixed in | residual RF cannot address |
| L8 | Swarm | A6, several bearings, adaptive channels | capacity, multi-vendor, press go |
| Difficulty knobs: count, simultaneity, spacing, autonomy mix, number of bearings, altitude and terrain masking, link types, speed, adaptiveness. From L6 up, jamming alone cannot protect the asset; the tool reports that leakage separately and says another layer is needed. |  |  |  |

**3.8 Power model.** Each node draws power set by its antennas' radiated power, a configurable efficiency and overhead, and is bounded by a per-node power budget (parameterised). Supply comes from a power station in the map (reached by a cable run up to a configurable length, with a cost per length), from a generator the player places (capacity, endurance, cost), or from a battery. The planner sees unmet draw and endurance against the mission duration.

**3.9 Extensibility.** MuJoCo is the 3D world and physics base. Drones and convoy vehicles are platform-registry entries, so ground, fixed-wing or surface vehicles can be added later without changing the core.

**3.10 Two-team play and learning.** Two teams can play the same scenario: blue (defence) controls layout and antenna behaviour, red (attack) controls the waves, within budgets that make each drone autonomy level cost something. Either team can be a human, a scripted agent, the optimiser, or a trained RL policy. The environment is built to be compatible with PufferLib ([puffer.ai](http://puffer.ai)) so policies can be trained on top. The campaign levels are the training curriculum. Trained policies are scored by breaking level and P(protect) on held-out seeds and levels.

## 4.0 Environment

Terrain, vegetation and buildings (only as they appear in the surface model), first-order weather modifiers, power stations in the map and player-placed generators, road access, and the locations to protect. Venue: laptops, possibly poor connectivity, so everything runs offline once cached. Delivered as a Docker image for a reproducible environment, with the viewer path per laptop OS proven at G0.

## 5.0 Support environment

Single-user local tool, rebuilt from the repository. Automated: tests that check the maths on every build. Human: all model and parameter judgement, the demo script, and every autonomy go decision. No outward actions.

## 6.0 Operational scenarios

**6.1 Nominal.**

- **[DRM-0100] Site defence.** Planner enters a coordinate, terrain loads, a protected asset is marked with a standoff radius. Planner places nodes, configures each antenna, powers them, picks a level, runs 200 trials. Result: P(protect) with interval, J/S maps, the residual from drones jamming cannot stop.
- **[DRM-0150] Campaign.** Planner starts at L1 with a node budget, plays levels, passes or adjusts. A pass needs P(protect) at or above a per-level threshold (default proposal 0.9). A saved layout can be swept across all levels to find its breaking level, the first level it fails.
- **[DRM-0200] Convoy.** Planner draws a route along a road, sets speed and vehicles, adds nodes along the road or escort nodes. Result: exposure windows below the planner's threshold.
- **[DRM-0250] Power planning.** Planner sees map power stations, places generators, connects nodes, and reads unmet draw and endurance. A node without enough supply is flagged and cannot be run.
- **[DRM-0300] Generative layout.** Planner draws allowed regions and exclusion zones, sets max nodes, antennas per node and power sources, picks objectives. The optimiser returns a Pareto set. Planner picks a point; the layout appears with a plain statement of what is given up against the baseline.
- **[DRM-0400] Press go.** A drone wave is detected. The system proposes an allocation of antennas across two simulated vendors with different native formats. Operator confirms or edits; the rationale is logged.
- **[DRM-0500] Demo script (three minutes).** Load site, show map power stations, place a node with four antennas of different roles, show J/S in 2D then 3D, run L1 to L3, show burn-through and the A5 residual, run the optimiser, pick a Pareto point, run the convoy, press go. Run only as far as the cut line reached.

**6.2 Off-nominal.**

- **[DRM-0600] Node or power lost.** Dependent nodes go dark; coverage and P(protect) re-evaluate.
- **[DRM-0610] Drone adapts.** A hopper changes channel after being jammed; follower or sweep wins or loses.
- **[DRM-0620] Unjammable drone.** Reported as unaffected by RF means; no protection is claimed.
- **[DRM-0630] Self-interference.** A jammer footprint overlaps the convoy's own radios or GNSS; the blue-force cost is flagged.
- **[DRM-0640] Out-of-model input.** A band, power or bandwidth outside the supported range is rejected with a message, not clamped.
- **[DRM-0650] Burn-through.** A drone flies toward its operator or the asset and the link recovers; the recovery point is shown.

**6.3 Critical events.** First end-to-end loop shown; optimiser first returns a Pareto set; demo freeze; judging.

**6.4 End state.** Saved scenario, layout, seeds and report that reproduce the same result.

**6.5 Stretch scenarios.**

- **[DRM-0700] Player campaign.** A player picks a real-world location, builds and powers a layout, plays levels. If opted in, the result record uploads with the location coarsened.
- **[DRM-0710] Data control.** The player sees what would be uploaded, turns upload off, and deletes everything uploaded.
- **[DRM-0800] Red against blue (stretch).** Two policies play the same level: a blue policy controlling antennas and allocation, and a red policy choosing waves within its budget. Results are scored; an opponent pool of earlier policies and scripted baselines keeps training honest. Run on the fast fidelity tier, validated on the full tier.

## 7.0 Impact

Seb's unpaid time; reputation (a model that overclaims harms credibility more than a narrow honest one); legality (never connect to a transmitter). Stretch only: players may choose sensitive real sites; player location can reveal a home; the retail layer is months of work with no demonstrated revenue.

## 8.0 Risks

See assessment section 7.

## Appendix: acronyms

EW electronic warfare; DEM digital elevation model; J/S jam-to-signal ratio; MORA modular open RF architecture; MVP minimum viable product; CL cut line; RL reinforcement learning. Status: final v1.0, 28 Nov 2026.