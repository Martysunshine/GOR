# Feasibility assessment

**Version 1.0, 28 Nov 2026.** Depth: rough order of magnitude. Decision maker: Seb. Verdict Go was his call before this assessment; this page records why it holds and what would stop it. Supersedes drafts v0.1 to v0.3. Companion pages: ConOps, System requirements, Logical decomposition and architecture.

## 0. Identification

| Field | Value |
| --- | --- |
| Idea | Bullet Proof |
| Assessor | Hermes (with Seb) |
| Programme | Standalone |
| Hackathon | unnamed, today (28 Nov 2026); duration and judging unknown, so scope is planned by cut lines (section 5.4) |
| Stack | Rust; MuJoCo as the 3D world and physics base; MuJoCo viewer plus egui panels; Docker for a reproducible multi-platform environment |

## 1. Problem and opportunity

EW planners place jamming and EW equipment on digital maps, weighing terrain, weather, power sources and the locations to protect, but cannot test the plan against threats or missions. Three gaps: layout under many constraints, simulation against different threat profiles, and mission defence such as a convoy on a road. A structural fourth: jamming systems from different vendors run different software and operators specialise in one, so there is no integrated picture.

The threat is a set of autonomous or remotely piloted aerial systems (drones), parameterised or played as waves in levels of rising difficulty. Jamming only reaches the links a drone depends on, so the autonomy level of the drone is the main difficulty lever, and some drones (fibre-optic, autonomous terminal homing) cannot be stopped by RF means at all.

**Prior art, checked.** CloudRF already offers terrain-aware RF planning through an API, J/S (jam-to-signal) mapping, Monte Carlo runs and MANET planning ([interference analysis](https://cloudrf.com/interference-analysis/), [supported technologies](https://cloudrf.com/supported-technologies/)). The RF-planning half exists. The unclaimed part is the closed loop: moving, escalating drone threats, a defended mission, a generative layout optimiser with power constraints, and a vendor-neutral control layer. The generative-design model is [VU.CITY](http://VU.CITY) SiteSolve ([SiteSolve](https://www.vu.city/sitesolve)). The open-architecture push is real: MORA decomposes monolithic RF systems into shared devices with open interfaces to break vendor lock-in ([MORA v2.5](https://govtribe.com/file/government-file/fy22c5isrcmoss-mora-specification-v2-dot-5-20221221-final-dist-a-approved-23-1003-dot-pdf)).

## 2. Stakeholders

| Stakeholder | Needs to see | Influence |
| --- | --- | --- |
| Judges | working loop live, honest limits | decides outcome |
| Seb and team | scope that fits the window | high |
| EW planners (target users) | trusted, explainable results, assumptions on screen | indirect |
| Regulator (UK) | simulation only, no emission | constraint |

## 3. Objectives and measures

All thresholds are proposals for Seb to confirm; none is measured.

| Need | Objective | MOE | Threshold | Goal |
| --- | --- | --- | --- | --- |
| Plan a layout on real terrain | place nodes with N antennas each and see J/S per drone link | J/S map from a real DEM | in the demo | updates within 1 s of a move |
| Power the layout | supply nodes from map power stations, generators or batteries | unmet draw shown, endurance vs mission | in the demo | optimiser-aware |
| Test against drones | waves at rising levels | P(protect) with interval; breaking level | 3 levels | 8 levels |
| Defend a mission | convoy along a road | exposure windows | 1 route | escort nodes |
| Trade off | optimiser returns a Pareto set | 3 objectives linked to the map | 3 | 5 |
| Integrate vendors | one control surface over differently configured systems | 2 simulated vendors | 2 | press go with confirm |

## 4. Options and decision

| # | Option | Distinguishing factor |
| --- | --- | --- |
| 0 | Do nothing; slides only | no build |
| 1 | Full scope | breadth |
| 2 | Thin vertical slice, own RF physics, MuJoCo as the 3D and physics base | owned core, narrow |
| 3 | Thin slice, RF effect from the CloudRF API | bought physics, narrow |

Criteria and weights were fixed before scoring: demo credibility 0.25, physics defensibility 0.20, low effort 0.25, differentiation 0.15, ownership of the core 0.15. Scores are my judgement, not measurements; totals were computed in a script. Weighted totals: option 0 = 3.0, option 1 = 4.3, option 2 = 6.3, option 3 = 5.1. Option 3 overtakes option 2 if the physics weight rises above about 0.35. The ranking is moderately robust, not strongly so. **Selected: option 2**, with CloudRF as an optional external reference for one scenario. Note: I relabelled the criteria after scoring, so treat the ranking as indicative.

## 5. Feasibility

**5.1 Technical (Medium).** Buildable by a small team plus agents for a thin slice. Facts checked:

- MuJoCo supports height-field terrain ([XML reference](https://mujoco.readthedocs.io/en/latest/XMLreference.html)) and has no RF model, so the RF layer is custom regardless of language. It is Apache 2.0 licensed ([licence](https://github.com/google-deepmind/mujoco/blob/main/LICENSE)).
- MuJoCo is the 3D world and physics base so that other autonomous vehicle types can be added later through a platform registry.
- Rust wrapper `mujoco-rs` 7.1.0 binds MuJoCo 3.17.0 (minimum Rust 1.95), with a native viewer and an egui layer ([crates.io](https://crates.io/crates/mujoco-rs)). Per its install guide, the viewer on macOS needs a patched glutin, and offscreen rendering is only truly available on Linux with a suitable driver ([install guide](https://mujoco-rs.readthedocs.io/en/latest/installation.html), [docs.rs](https://docs.rs/mujoco-rs/latest/mujoco_rs/)).
- A mirror of the MJCF docs (MotrixSim, not MuJoCo) states a height field has a 50-contact limit per geom and does not collide with other height fields or planes ([mirror](https://motrixsim.readthedocs.io/en/latest/user_guide/getting_started/mjcf_reference.html)). Verify against MuJoCo's own docs.
- Terrain: Copernicus GLO-30, a 30 m digital surface model that includes buildings and vegetation ([AWS registry](https://registry.opendata.aws/copernicus-dem/)).
- **Critical open point: Docker and the viewer.** Docker is wanted for multi-platform use, and the 3D interface is the MuJoCo viewer, a native OpenGL window. My understanding (not checked here) is that showing a GUI from a container works readily on Linux and is awkward on macOS and Windows. Plan: the container is the reproducible build and headless environment (tests, optimiser, benchmarks); the viewer path per OS is proven at gate G0 on each team laptop. See the architecture page.
- Second G0 unknown: whether a J/S heatmap can be drawn inside the MuJoCo viewer. Fallback: the 2D map mode is an egui canvas that draws terrain shading and the heatmap, with the MuJoCo viewer as the 3D view.

**5.2 Operational.** Laptop, CPU only, offline once the terrain is cached.
**5.3 Cost.** Near zero in cash. His time is the cost.
**5.4 Schedule.** The hackathon is today and its length is unknown, so the build is planned by cut lines, each a runnable demo: CL1 Core demo (G0 to G3), CL2 Design loop (G4 to G5), CL3 Integrated (G6). Stop at the last cut line that is complete when time runs out.
**5.5 Resource.** Hours unknown. EW domain review is the gap; it is deferred to after the hackathon and the demo is labelled indicative.
**5.6 Legal.** Using apparatus to interfere with wireless telegraphy is an offence under section 68 of the Wireless Telegraphy Act 2006 ([legislation.gov.uk](https://www.legislation.gov.uk/ukpga/2006/36/section/68)); Ofcom does not authorise jammers ([Ofcom](https://www.ofcom.org.uk/spectrum/radio-equipment/radio-spectrum-and-the-law)). This project is simulation only. Licence review (data, imagery, the Rust wrapper, attribution wording, Steam content rules) is deferred at Seb's instruction.
**5.7 Market.** Unproven; no demand evidence gathered.
**5.8 Strategic fit.** Fits his interest in where to exercise autonomous systems and controls. Unpaid early-stage work: it earns only if it converts into a prize, a role or a conversation.

## 6. Agent offload and people

Build is expected to be mostly agent-written (his stated approach). The offload ratio is an estimate, not demonstrated. Human-only residue: specification, review of the RF and power models, drone and threat parameter sanity, integration debugging, the demo script. Autonomy level L1 to L2 (agent writes, he reviews each merge). Quiet-failure guard: oracle tests (requirements section 13) run on every build in the container. No hire is justified. The real gap is a reviewer for EW and drone behaviour, deferred to after the hackathon.

## 7. Risks

| ID | Risk | L | C | Mitigation |
| --- | --- | --- | --- | --- |
| R1 | RF model not credible to an EW judge | M | H | model card on screen, oracle tests, reviewer after the event |
| R2 | MuJoCo viewer or overlay does not work on a team laptop | M | H | G0 spike per laptop; egui 2D fallback; headless demo recording |
| R3 | Scope creep | H | M | tiers and cut lines fixed in the requirements |
| R4 | Optimiser overfits one threat set | M | M | evaluate across levels; breaking level objective |
| R5 | Demo fails on the day | M | H | offline cache, one-command start, recorded fallback run |
| R6 | Read as operational advice | L | H | indicative banner, assumptions shown |
| R8 | Unjammable drones undermine the pitch | M | M | include them; report the residual honestly |
| R9 | Dual use of real-site play (stretch) | M | H | generic threats and parameters; location policy; review before release |
| R10 | Player location data identifies a home (stretch) | M | H | opt-in, coarsened location, resettable ID, deletion |
| R11 | Retail layer swallows the project (stretch) | H | M | keep S or F; hooks only; demand test first |
| R12 | Valve rejects on content grounds (stretch) | L | H | read Valve rules before the retail build |
| R13 | Docker cannot show the viewer on macOS or Windows | M | M | native build path documented; container for headless |
| Fact behind R8: fibre-optic FPV drones have no radio link to jam ([Atlantic Council](https://www.atlanticcouncil.org/blogs/ukrainealert/fiber-optics-drones-have-emerged-as-critical-kit-for-both-russia-and-ukraine/), [TWZ](https://www.twz.com/news-features/inside-ukraines-fiber-optic-drone-war)). |  |  |  |  |

## 8. Kill criteria

- Re-scope if the organiser's rules forbid defence or EW subject matter.
- If the MuJoCo viewer cannot display terrain on any team laptop at G0, fall back to an egui 2D map with headless MuJoCo; the demo loses the 3D view.
- Re-scope if no J/S map from a real DEM is on screen by G1.
- Do not present if the worked J/S examples fail.

## 9. Verdict

| Verdict | Confidence | Offload ratio | First hire | Date |
| --- | --- | --- | --- | --- |
| Go | Medium | not demonstrated | none | 2026-11-28 |

## 10. Stretch: a game on Steam with consented data gathering

Not part of the Go. Facts checked: Steam Direct costs 100 USD per app, non-refundable but recoupable after 1,000 USD adjusted gross revenue ([fee](https://partner.steamgames.com/doc/gettingstarted/appfee)); Valve reviews the store page and build and requires disclosure of EULA, third-party accounts and anti-cheat ([review process](https://partner.steamgames.com/doc/store/review_process)). Not checked: Valve's content rules for a defence-themed game, data-protection duties for player data, and demand. Player data records how people play a model, not real RF performance; its honest uses are design priors, hard scenarios, and training or checking the optimiser and allocator. Recommendation: decide after the hackathon, build only the cheap hooks now (architecture A10 to A14), run a demand test, and complete legal and data-protection review before any release or any collection from other people.

## 10b. Learning on top (PufferLib)

Seb's requirement (28 Nov 2026): attack and defence strategies playable by both teams, RL models trainable on top, compatible with [puffer.ai](http://puffer.ai). Facts checked: PufferLib is an RL library whose native environments are C code writing into contiguous buffers shared across thousands of instances, with no allocation after initialisation, and it supports Gymnasium and PettingZoo through compatibility layers; it is MIT licensed ([docs](https://puffer.ai/docs.html), [2.0 release](https://puffer.ai/blog/2.0/), [stack](https://puffer.ai/blog/stack/)). The design consequence is a fixed-size environment interface with caller-supplied buffers behind a C ABI, built as thin hooks in the hackathon and trained on after it (requirements section 20, architecture section 9). **Honest limit:** Ocean environments are simple C running millions of steps per second; ours includes MuJoCo, terrain line of sight and power checks and will be far slower, so a fast fidelity tier is part of the design and no speed is claimed before the benchmark. Training is stretch and is not part of the Go.
New risks. R14: learned attack policies encode how to defeat defences (mitigation: generic parameters, no red policies tied to real locations published). R15: sim-to-sim gap between the fast and full tiers makes trained policies look better than they are (mitigation: report the gap, validate on the full tier). R16: reward design lets the red team find a degenerate exploit, such as always sending drones jamming cannot stop (mitigation: budgets that price each autonomy level, and reporting RF-immune leakage separately).

## 11. Next step

Gate G0 on each team laptop: toolchain builds in the container; a MuJoCo model with a height field from one real DEM tile shows in the viewer; one drone body follows a path. Unlocks G1.

## 12. Evidence

All links above were fetched on 28 Nov 2026. Matrix scores are judgement. Worked J/S examples are on the requirements page. Status: final v1.0, 28 Nov 2026.