# Logical decomposition and architecture

**Version 1.0, 28 Nov 2026.** Derived from the ConOps and requirements. Supersedes drafts v0.1 to v0.3. Module names are placeholders. Anything marked 'mine' is my modelling judgement, not a cited fact, and goes to a reviewer after the hackathon.

## 1. Functional decomposition

| ID | Function | What it does | Main requirements |
| --- | --- | --- | --- |
| F1 | Terrain service | fetch, cache and resample elevation; line-of-sight and viewshed queries | MAP |
| F2 | World model | nodes, antennas, power sources, drones, assets, missions, constraints; scenario save and load | JAM, PWR, AST, UI-002 |
| F3 | Platform and physics | MuJoCo world: height-field terrain, platform bodies from a registry, failsafe outcomes | VEH, SIM-003 |
| F4 | RF engine | antenna patterns, path loss, J/S, strategy factors, link state, detection | RF |
| F5 | Power model | draw, budgets, sources, connections, endurance, feasibility | PWR |
| F6 | Threat director | reads level files, spawns waves, runs each drone's state machine and link-loss response | THR |
| F7 | Simulation and metrics | time loop, Monte Carlo, record and replay, P(protect), breaking level, exposure windows | SIM, MIS |
| F8 | Optimiser | constraints, objectives, multi-objective search, Pareto set, tradeoff statements | OPT |
| F9 | Vendor layer | capability descriptor, two simulated vendors, allocator, confirm gate | AUT |
| F10 | Presentation | MuJoCo viewer (3D), egui 2D map and panels, Pareto plot, report | VIEW, UI |
| F11 | Learning environment | fixed-size env interface, two teams, rewards, budgets, self-play hooks | RL |
| F12 | Assurance | oracle tests, determinism, model card, banner, version stamp | RF-008, RF-009, LEG |

## 2. Architecture constraints (the ones that matter)

- **A1. The sim core is a library with no UI dependency.** Optimiser, Monte Carlo and the learning environment call it headless. State this in every agent prompt; vibe coding breaks it first.
- **A2. The RF engine is a pure function of a world snapshot and time.** Parallelises and tests cleanly.
- **A3. Two evaluation paths, one set of maths.** The UI heatmap samples a grid. The simulation, optimiser and learning environment evaluate only the links that exist at each step. Both call the same path-loss and J/S functions.
- **A4. One terrain dataset,** read-only and shared. The MuJoCo height field is a downsample of it; the RF engine uses full resolution; the difference is on the model card.
- **A5. Determinism.** Per-trial seeded streams, fixed iteration order, no wall clock in results.
- **A6. Vendor systems sit behind one interface;** the antenna is the unit of allocation.
- **A7. The model card is generated from the engine's metadata,** not written by hand.
- **A8. Levels are data.** The threat director has no level-specific code.
- **A9. Autonomy is a property, not a type.** One drone struct with an autonomy level and a list of links.
- **A10. Versioned schemas** for scenario, layout and result records.
- **A11. One self-contained result record per run.** The only thing that could ever leave the machine.
- **A12. Telemetry boundary.** Any upload lives in one module, off by default, absent from the core. The core never touches the network.
- **A13. Two front ends, one core:** Game mode and Planner mode.
- **A14. No real-site or real-system parameters** in code or assets. Libraries are generic and labelled.
- **A15. Platform registry.** Every moving entity is a MuJoCo body built from a registry entry (MJCF model, controller, parameters, RF links). Other vehicle types arrive as entries, not core changes.
- **A16. The learning interface uses caller-supplied buffers and fixed-size arrays and allocates nothing per step.** This is the shape PufferLib's native API wants (section 9). It costs little at G0 and a rewrite later.
- **A17. Teams are first-class.** Blue and red have separate observation and action specs; the core never assumes a scripted opponent.
- **A18. Fidelity tiers.** A fast tier (kinematic drones, coarse RF rate, MuJoCo off for threats) for training and optimisation, and a full tier (MuJoCo) for demos and validation. The difference is measured and reported.

## 3. Product breakdown

| Module | Holds | Depends on |
| --- | --- | --- |
| terrain | F1 | none |
| world | F2, F5 | terrain (read) |
| rf | F4 | terrain, world snapshot |
| physics | F3 | terrain, MuJoCo |
| sim | F6, F7 | world, rf, physics |
| opt | F8 | sim |
| vendors | F9 | world, rf |
| env | F11 | sim |
| ui | F10 | all of the above; nothing depends on it |
| cli | headless run, optimise, benchmark | sim, opt, env |

## 4. Data model (a design, not code)

| Entity | Fields |
| --- | --- |
| Node | id, position, height, platform, power budget (parameter), supply, endurance, antennas (a list of N) |
| Antenna | antenna type, gain, pattern and pointing, frequency range, power range, waveform, maximum bandwidth, jamming strategy, role, amplifier efficiency |
| Role | deny command, deny video, deny navigation, deny mesh, unassigned (label only) |
| PowerSource | kind (power station, generator, battery), location, capacity, endurance, cost, signature (stretch) |
| Connection | node to source, cable length, cost per length |
| Platform entry | MJCF model, controller, parameters, list of RF links |
| Drone profile | platform entry, autonomy level A0 to A6, links, count, spawn, approach, link-loss responses |
| Level | list of waves; each wave: count, mix, bearings, spacing, adaptiveness, altitude |
| The RF engine evaluates each antenna as its own emitter and sums contributions at each victim receiver. Cost scales with total antenna count; benchmark against RF-007. |  |

## 5. Models (first-order; mine unless cited)

J/S from Adamy ([JED 1996](https://www.thefreelibrary.com/Jamming+technique+-+burn-through.-a018583640)); two-ray loss from Warrington ([JED 2022](https://www.jedonline.com/2022/08/17/jamming-efficacy-of-communications-links/)).

```
J_rx = P_J + G_J(toward victim) - L_J + G_R(toward jammer)        [dBm]
S_rx = P_T + G_T(toward victim) - L_S + G_R(toward transmitter)    [dBm]
J/S  = J_rx - S_rx                                                 [dB]
Free space   L = 32.44 + 20 log10 f(MHz) + 20 log10 d(km)
Two-ray      L = 120 + 40 log10 d(km) - 20 log10 h_t(m) - 20 log10 h_r(m)
No line of sight: add a single knife-edge diffraction loss (standard approximation; reference not yet pinned)
Power: draw = sum over antennas of (radiated power / amplifier efficiency) + node overhead; must not exceed budget or supply
```

**Strategy factor on jammer power inside the receiver band (mine).** Spot: 0 dB. Barrage: 10 log10(overlap / B_J). Sweep: time-in-band fraction d = overlap / B_sweep. Pulse and comb: duty and tooth overlap (stretch). Follower: ineffective if the victim's hop dwell is shorter than detection plus reaction delay (stretch).
**Threshold.** Required J/S = base for the modulation + processing gain G_p = 10 log10(spread bandwidth / data rate). Required J/S varies widely, about 0 to 40 dB or more; Adamy uses 10 dB as nominal. Link failure probability = logistic((J/S_eff - threshold) / w). All thresholds are ranges to review.
**Self-interference and detection** reuse the same engine (J/S at blue receivers; received power of a drone emitter at a node).

## 6. MuJoCo as the base

MuJoCo is the 3D world and physics base so that other autonomous vehicle types can be added later. It supports height-field terrain ([XML reference](https://mujoco.readthedocs.io/en/latest/XMLreference.html)); it has no RF model, so F4 is custom. Design:

- A scenario compiles to a MuJoCo model: the terrain height field, platform bodies from the registry, static bodies for nodes and power sources (for picking and display).
- Drones use a simplified flight controller, not full rotor dynamics, so contact and rotor tuning does not eat the schedule. Failsafe outcomes (land, crash) come from the physics.
- The 3D view is the MuJoCo viewer. The 2D map mode is an egui canvas with terrain shading and the J/S heatmap, drawn from the same world state; egui is available through the wrapper's viewer layer ([crates.io](https://crates.io/crates/mujoco-rs)).
- **Unverified, test at G0 (V1):** whether a heatmap overlay can be drawn in the viewer, and whether the egui panels run alongside it. If not, the heatmap lives only in the 2D view.
- **Check at G0:** the 50-contact limit and the no height-field-collision rule quoted from a mirror ([MotrixSim](https://motrixsim.readthedocs.io/en/latest/user_guide/getting_started/mjcf_reference.html)) against MuJoCo's own documentation; they matter for ground vehicles on a large height field.

## 7. Docker and platforms

Seb's decision: laptops only, multi-platform, rely on Docker. The tension: Docker gives a reproducible environment, but the MuJoCo viewer is a native OpenGL window. Facts: the Rust wrapper supports Linux, Windows and macOS; on macOS the viewer needs a patched glutin, and truly offscreen rendering is only available on Linux with a suitable video driver ([install guide](https://mujoco-rs.readthedocs.io/en/latest/installation.html), [docs.rs](https://docs.rs/mujoco-rs/latest/mujoco_rs/)). My understanding, not verified here: GUI from a container works readily on Linux and is awkward on macOS and Windows.
**Plan.** The container is the reproducible build and headless environment (tests, optimiser, benchmarks, training). The viewer path per laptop OS is proven at G0: on Linux through the container with display forwarding, on macOS and Windows through a documented native build with the container as fallback. If a laptop cannot show the viewer, the demo falls back to the egui 2D view driven by that laptop's headless run, and a recorded 3D run is shown instead.

## 8. Decisions (closed by Seb)

| ID | Decision | Residual risk |
| --- | --- | --- |
| D1 | MuJoCo is the 3D interface and physics base from the start, extensible to other autonomous vehicles | viewer overlay and contact limits (G0) |
| D2 | One Rust binary with the MuJoCo viewer; egui for panels and the 2D map | viewer on macOS and in Docker (section 7) |
| D3 | Rust | binding gaps; fallback is the C API through bindgen, checked at G0 |
| T4 | Per-node power budget is a parameter; power stations exist in the map; the player places generators | none |

## 9. Learning environment (PufferLib compatibility)

**Requirement.** Attack and defence strategies can be played by both teams, and RL models can be trained on top, compatible with PufferLib ([puffer.ai](http://puffer.ai)).
**What PufferLib asks of an environment, from its docs.** PufferLib is an RL library with a training core (PuffeRL) and Ocean, a set of C and CUDA environments ([docs](https://puffer.ai/docs.html)). Native environments are written in C; observations, actions, rewards and terminals are big contiguous buffers shared across thousands of environment instances. The 2.0 notes add: no dynamic allocation after initialisation, environments write observations straight into the training buffers, binding to Python through a Cython layer, a native PufferEnv API of under 100 lines, and compatibility with Gymnasium and PettingZoo through emulation layers ([2.0 release](https://puffer.ai/blog/2.0/), [stack](https://puffer.ai/blog/stack/)). It is MIT licensed. [puffer.ai](http://puffer.ai) also credits a MuJoCo bindings contributor and a Drone environment; I have not inspected either.
**Consequences for Bullet Proof.**

- The core exposes `reset(seed, config)` and `step(actions)` with fixed-size numeric arrays through a C ABI, writing into caller-supplied buffers and allocating nothing per step (A16). Rust can export a C ABI; a thin Python wrapper then presents a Gymnasium or PettingZoo style API. That wrapper is the only Python and is built when training starts.
- Many independent environment instances can run in one process (RF-009, RL-009).
- Honest limit: Ocean environments reach millions of steps per second because they are simple C. Ours includes MuJoCo, terrain line-of-sight and power checks, so it will be far slower. The fast fidelity tier (A18) exists for that reason. Report measured steps per second per core; do not claim a figure before the benchmark (RL-015).
**Two teams.**
- **Blue (defence).** Layout is fixed per episode in the first formulation. Runtime actions per antenna: on or off, strategy, band, power level, pointing; allocation across vendors. A second formulation (stretch) is a build phase: place a node, set its antennas, connect power, then play the wave.
- **Red (attack).** Actions per wave: drone mix, spawn bearing and time, route choice, adaptation; per-drone control for swarms (stretch). A budget makes each autonomy level cost something, so the attacker cannot always send A5; the defender has node and power budgets.
- **Rewards** are configurable from a file; default is zero-sum between teams on protect and leakage, with cost, self-interference and energy terms.
- **Observations** have two modes: full state (fast to prototype) and partial, where blue only sees what node receivers detect (needs RF-012).
- **Curriculum and baselines.** The campaign levels are the curriculum. Baselines are the scripted wave director, the optimiser's Pareto layouts as fixed opponents, and random. Evaluation uses breaking level and P(protect) on held-out seeds and levels.
- **Sim-to-sim gap.** Train on the fast tier, validate on the full tier, and report the difference.
**Dual use note.** Learned attack policies encode how to defeat defences. Keep drone and RF parameters generic, and do not publish trained red policies tied to real locations.

## 10. Build sequence: gates and cut lines

The hackathon is today and its length is unknown. Each cut line is a runnable demo; stop at the last complete one.

| Gate | Done means | Verifies |
| --- | --- | --- |
| G0 spike | container builds; viewer path proven on each team laptop; MuJoCo height field from one real DEM tile shows; one drone body follows a path; heatmap overlay question V1 answered; env buffer shape sketched | D1 to D3, ENV, MAP-001..003, SIM-001, SIM-003, VEH-001 |
| G1 map and RF | terrain in 2D and 3D; a node with N antennas placed; J/S heatmap; oracle tests V-1 to V-3, V-11 | RF-001, RF-002, VIEW-001..003, JAM-012 |
| G2 drones | threat director with L1 to L3; link states; failsafe outcomes in MuJoCo; Monte Carlo and P(protect); V-4, V-7 | THR, SIM, MIS-001, VEH-002 |
| G3 antennas and power | per-antenna panel, strategies, roles; power stations, generators, supply checks; V-5, V-10 | JAM, PWR |
| **CL1 Core demo** | G0 to G3 complete |  |
| G4 optimiser | constraints including power; objectives including breaking level; Pareto set and linked plot; V-8; learning env shim (RL-001..004, RL-009, RL-015) | OPT, THR-014 |
| G5 convoy | route, exposure windows, ground vehicles | AST-002, MIS-002 |
| **CL2 Design loop** | G4 to G5 complete |  |
| G6 vendors | descriptor, two simulated vendors, confirm gate; L7 and L8 | AUT |
| **CL3 Integrated** | G6 complete |  |
| G7 freeze | demo script run twice offline from a clean checkout; banner; report; V-9, V-12 | all M |
| G8 learning (stretch) | blue policy trained against the scripted director on L1 to L3 and beating random; two-team self-play harness | RL-010..014 |
| Order rationale: the J/S map is the first thing a judge understands; the optimiser is the second; the convoy and vendors extend a loop that already works; learning builds on the headless core. |  |  |

## 11. Stretch hooks (Steam and data)

A10 to A14 are the hooks. Nothing is uploaded in the hackathon build. The retail game and data gathering are decisions for after the hackathon (assessment section 10).

## 12. Not decided here

Target evaluation time per layout, steps per second goal for training, reward weights, pass thresholds (default 0.9, proposal), the waveform list and node antenna cap (cap 8, proposal), and whether to use NSGA-II or NSGA-III: pymoo recommends NSGA-III beyond two objectives ([NSGA-II](https://pymoo.org/algorithms/moo/nsga2.html), [NSGA-III](https://pymoo.org/algorithms/moo/nsga3.html)); start with NSGA-II for simplicity and compare. Status: final v1.0, 28 Nov 2026.