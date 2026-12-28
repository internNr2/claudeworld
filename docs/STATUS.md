# Claudeworld — Project Status

> Last updated: 2026-12-28 · Round 12 complete on `main`, Round 13 (ravine flora and water) on `feat/r13-ravine-flora-water` · **1,449 passing tests**, 0 clippy warnings.
> Target hardware: MacBook Pro M1 Pro (10 cores, 32 GB unified memory, macOS Metal).

---

## Quick Start

```bash
# Play survival in a smooth-rendered world (spatial audio on, F1 for controls, F3 for debug)
cargo run --release -p cw_app -- --renderer smooth --world worlds/dev --seed 1 --survival

# Open the visual/engineering Lab (sun, weather, micro-voxel workbench, fauna, stream)
cargo run --release -p cw_app -- --renderer smooth --lab

# Dusk hillside factory demo (bloomery + piped boiler + turbine + wired micro-lamp)
cargo run --release -p cw_app -- --renderer smooth --world /tmp/cw_factory_demo --seed 1 --set industry_world_demo=1

# Run the full quality gate (fmt, clippy -D warnings, nextest, doc tests)
./scripts/check.sh
```

## Key Controls (Smooth Survival Mode)

| Key | Action |
|---|---|
| `WASD` / `Shift` / `Space` | Smooth walk / Sprint (FOV kick + energy) / Jump |
| `V` | Toggle Survival walk vs. Fly mode |
| `Q` / `1–9` | Cycle tools (hand, starter, sculpted) / select placement material |
| `H` | Pick berries / clear understory shrub (conserved biomass, persisted), pick up loose stones and sticks |
| `E` | Use the aimed machine, else pick up the aimed loose stone or stick, else drink |
| `Z` | Zoom into 3D in-world `32³` micro-sculpting workspace (`T` = Take Tool, `X` = Carve, `A`/`P` = Ports) |
| `K` / `Shift+K` / `U` | String 3D copper wire / remove wires / flip knife switch |
| `N` / `Shift+N` | Build / dismantle `cw_sim_chem` machines (`E` load/collect/ignite, `O` vent, `J` link) |
| `C` / `X` | Roast raw food at the aimed fire or hot machine / eat the richest food |
| `T` / `Shift+T` | Shoot or throw the projectile in hand (hold to repeat; costs its ammunition on foot, free in fly mode) / next projectile |
| `L` / `M` | Toggle handheld lantern / open Micro-Voxel Workbench window |
| `Tab` / `F1` / `Esc` / `F3` | Inventory / Controls & Audio Volume / Pause & Save / Debug windows |

---

## Completed Milestones & Rounds

### Core Simulation & Voxel Foundation (M0 – M8)
- **M0–M2:** Workspace, `cw_core`, `cw_data` (RON registries), `cw_voxel` (10 cm sparse bricks), `cw_render` (GPU brick raymarcher), `cw_worldgen` (geology, strata, ores, rivers, biomes), chunk streaming & diff saves.
- **M3–M5:** Granular landslides (`cw_sim_granular`), structural collapse & Rapier rigid debris (`cw_sim_structural`, `cw_physics`), GPU shallow water + hydraulic erosion + 3D fluid coupling (`cw_sim_hydro`, `cw_sim_fluid3d`), Stationeers-style gas mixtures/pressure/heat/fire (`cw_sim_atmos`).
- **M6–M8:** Survival player body, mass inventory, tools, needs (`cw_game`), climate/plants/soil nutrients (`cw_sim_climate`, `cw_sim_plants`), autonomous fauna (`cw_sim_animals`), chemistry reaction engine, machines, pipes & power (`cw_sim_chem`).

### Smooth Renderer, Micro-Engineering & Playable Loop (Rounds 1 – 10)
- **Rounds 1–4:** `cw_render_smooth` (Surface Nets, CC0 BC3/BC5 triplanar scans, GTAO, f16 TAA), botanical `cw_flora` trees & octahedral impostors, 18-bone procedural skinned quadrupeds (rabbits, deer, wolves).
- **Round 5:** `sccache` + `cargo-nextest` dev speedup; locked-60 fps pacing, async far clipmap & cliff fin fix; Eco-style destructible trees/logs with end-grain caps & voxel boulders (ADR 0009); 0.11 ms volumetric cumulus clouds & Beer–Lambert river optics; **32³ Micro-Voxel Workbench v1** & Kirchhoff black-box compiler (`cw_sim_industry`, ADR 0010).
- **Round 6:** 11-layer procedural botanical card atlas; 9 mid-story & floor-clutter species with canopy/wood/rock clustering; backlit SSS & contact AO; coherent wind waves & 16-actor bend capsules; 0.02 ms ambient woodland particles (pollen, falling leaves, dusk fireflies); fauna shrub cover & browsing; **~13× faster async background meshing** (`mesh_worker.rs`, frustum-first `DirtyQueue`, coarse-first LOD, uniform skip).
- **Round 7:** Seamless 144 m voxel-to-far terrain (far meso-cliff relief, outer-ring height morph, far photoscan shading); climate-driven rain/snow particles, wet glossy surfaces, rain ripples, slope snow & seasonal foliage (8 specialized terrain pipelines); starry night sky, moonlit clouds, moonlight shadows, Purkinje shift & 32 dynamic local `PointLight`s.
- **Round 8:** World-placed 32³ micro-devices with Planck blackbody incandescent glow, turbine power taps & `micro_devices.ron` persistence; 3D noise-intersection caves & cliff grottoes with per-vertex underground sky-occlusion (`sky_vis`, +0.02 ms GPU); 2D topography-channeled climate wind & C/N/P/K-conserved `H` harvesting (`understory_edits.ron`).
- **Round 9:** 3D in-world zoom-in micro-sculpting (`Z`, exact 3D DDA raycaster, ghost/grid overlay); shape-evaluated physical tool crafting (`T`, mass-conserving survival sculpting); 3D catenary copper wires (`K`), multi-device Kirchhoff circuit solver & knife switch (`U`).
- **Round 10:** In-world machine building, tended hearths, overhead pipes & `machines.ron` saves (`N`/`E`/`O`/`J`); `malachite` copper ore & bloomery copper smelting; `ThermalRelay` bimetallic thermostat (420 K trip, 30 K hysteresis); smooth non-snappy walking, `Shift` sprinting, sculpted tool wear & clean player HUD; procedural spatial audio crate (`cw_audio` on `kira`, zero external audio files).

### Survival Depth & Living World (Round 11)
- **Round 11, Stage 1:** loose stones and fallen sticks to pick up (`E`/`H`, `pickup` in `scatter.ron`), so bare hands can start the tool chain; `Wooden shovel` blueprint and `durability_j` on the crafted tools; placed `ThermalRelay`s trip at 420 K; machines at human scale that stop the player; local lights fade in daylight.
- **Round 11, Stage 2:** five procedural bark styles per species (`bark_style`), buttress roots, limb collars and dead stubs within the old triangle budgets; autumn, evergreen and blossom colours per species and scatter rule; vines hanging over cliff lips and cave mouths.
- **Round 11, Stage 3:** plants, animals and sound settings survive a restart (`plants_state.ron`, `animals_state.ron`, `audio_settings.ron`; unreadable files are set aside as `.bad`); wind, rain and wet clothes chill the player, roofs, walls and caves shelter, fires and hot machines warm and dry; food roasts at a fire (`C`); `Sheltered` and `Warm` pills.
- **Round 11, Stage 4:** a living soundscape, still without audio files: leaves rustle with the wind and the foliage around the ears, crickets sing on mild dry evenings, birds call in the woods by day (most with a low sun), an owl hoots on calm nights, caves drip with echoes (`AmbientScheduler` in `cw_audio`, deterministic; silent when muted or scripted).
- **Round 11, Stage 5:** the sun of a persistent world follows the climate's clock through dawn, noon, dusk and night (`day_sun.rs`; `--sun` and the debug sliders pin it); wood laid by hand is drawn in the smooth renderer (`PLACED_STATE_BIT`), natural trees still only once; no rain or snow under roofs and in caves (`roof.rs`); with the atmosphere simulation off the open air refills the oxygen store and only water takes the breath.

### Ruins, Machines & Extremes (Round 12)
- **Round 12, Stage 1:** projectiles from `projectiles.ron` (slung stone, kinetic slug, EMP bolt) with gravity and drag, swept through every voxel so nothing is tunnelled through (`ProjectileWorld` in `cw_game`, 120 Hz, deterministic); ragged craters gated by hardness that feed the structural simulation, so shooting out a pillar brings down what stood on it; tracers, sparks, flashes and five procedural sounds; `T` / `Shift+T`, `--set ballistics_demo=1`.
- **Round 12, Stage 2A:** weathered ruins stamped into the terrain at generation from `structures.ron` (foundations, bunkers, watchtowers, broken pillars): at most one per 64 m cell, on dry level ground, a pure function of the seed.
- **Round 12, Stage 2B:** mechanical hostiles as data (`stalker_hound` in `animals.ron`): patrol, pursuit, strikes, health, EMP stun and salvage; armoured skinned mesh with a glowing visor that flickers out when stunned.
- **Round 12, Stage 3:** data packs (`--pack packs/earth_2100`); a stone-ring `campfire` for the first night (`MachineRole::Hearth`); smoke and steam stop at ceilings; felled logs that return to the voxel grid are drawn.
- **Round 12, Stage 4A:** heatwaves, superstorms and droughts of 2 to 5 game days from the seed (`extremes` in `cw_sim_climate`), with exact water books.
- **Round 12, Stage 4B:** `HeaterCoil`, `BeaconStrobe` (flashes by itself) and `ProximitySensor` micro-blueprints.
- **Round 12, integration:** projectiles take health from animals and machines (`hitboxes`, `apply_damage`; a machine rings of metal, a pulse only harms machines and stuns them); hounds hunt a walking player, their strikes hurt, and their salvage goes into the pack (`hostiles.rs`); placed proximity sensors react to animals and machines within 6 m, not to the player; `structures.ron` and `projectiles.ron` read through the data pack, and `earth_2100` has three times the ruins; `--set mech_demo=1`.

### Ravine Flora & Water (Round 13)
- **Folded fronds:** bracken, sedge and the sprays of hazel and saplings are folded along the midrib with separate normals per half, and range from young lime over mature green to dry golden brown (seeded vertex pigment; no new textures or draw calls).
- **Waxy leaves:** GGX sheen with a Fresnel `F0` of 0.035 on tree and understory leaves, dimmed by the sun shadow and the sky occlusion.
- **Waterline:** a wet band up to 0.35 m over the water, patchy algae and animated caustics on the bed and on boulders, from the water level of the hydro grid; a 256² caustic tile baked per frame, and a terrain variant drawn only in regions at open water.
- **Wind motion vectors:** the plants' previous positions use exactly the wind the last frame was drawn with.
- **GPU cost of the waterline** (primary pass): +0.09 ms in a wood with pools; +0.53 ms with a lake bed filling half the view, over the 0.1 ms target.

---

## Known Open Loops & Future Candidates
- The waterline shading misses its 0.1 ms budget where a lake bed fills the view (+0.53 ms, see the `cw_render_smooth` README). Half of that is the larger terrain shader: a separate pass over the bed, or shading it in the water pass, would be the next design to try.
- Waterline effects need the hydro grid: the Lab has none, so it shows no wet band, algae or caustics. Logs and plants in the water do not get them either.
- Plants pushed aside by an actor use its current position for their previous one, so their motion vectors miss the actor's own movement.
- Hostile machines only appear where a scene or the Lab spawns them: nothing places them at the ruins of a world yet. They notice the player by distance alone, also through walls.
- Projectile craters remove their mass from the world, and a thrown stone is gone (`ImpactKind::Voxel::carved_voxels` lists what was carved, for rubble later); falling debris is not hit by projectiles.
- The extreme events have no place in the HUD and no section of their own in `packs/earth_2100/climate.ron` (it runs on the defaults of `ExtremesConfig`).
- Wood laid before Round 11 Stage 5 carries no placed mark and stays invisible in the smooth renderer until it is laid again.
- Expand `assets/data/` scientific catalog (more plant/tree species inspired by MIT `ProcThreeTree`, minerals/alloys, chemistry chains, fauna).
