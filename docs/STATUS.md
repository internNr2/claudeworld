# Claudeworld — Project Status

> Last updated: 2026-12-29 · Rounds 1–18 complete, Round 19 (real OSM roads, anti-tiling wall weathering, on `feat/r19-osm-roads-arch-textures`) · **1,587 passing tests**, 0 clippy warnings.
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

# Survive on the real Monte Argentario: its terrain, coves and ruined buildings
cargo run --release -p cw_app -- --renderer smooth --pack packs/tuscany_2100 --world worlds/tuscany --survival

# Make a pack of any other place (needs uv; writes the heightmap, terrain_dem.ron, structures.ron,
# roads.ron and map.png)
uv run scripts/fetch_region.py --lat 42.422 --lon 11.115 --size-km 4.0 --out packs/tuscany_2100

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
| `Y` / `Shift+Y` / `R` | Build Mode on or off / next piece (also mouse wheel, `[` `]`) / turn it; right click stamps it |
| `C` / `X` | Roast raw food at the aimed fire or hot machine / eat the richest food |
| `T` / `Shift+T` | Shoot or throw the projectile in hand (hold to repeat; costs its ammunition on foot, free in fly mode) / next projectile |
| `L` / `M` | Toggle handheld lantern / open Micro-Voxel Workbench window |
| `F2` | Minimap: 600 m around the player / whole world / off |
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

### 60 fps & Simulation Sprint (Round 14)
- **Shadow cascade 0 is cached** like cascade 1: static casters in a map that reaches 1.6 m further than the view needs, moving things drawn over a copy. An edit after a quiet moment shows in the same frame; ground that keeps crumbling costs one redraw in six frames.
- **Half-resolution smoke and steam** with a depth aware upsample; **the sky drawn last**, behind everything opaque; **distance tiers** in the terrain shading (one projection from 50 m, two materials from 75 m; the relief maps stay, because fading them flattened the cliffs and gained nothing).
- **`--quality low|medium|high`** (default `high`): render scale 0.50 / 0.60 / 0.70, shorter GTAO, contact shadow and water reflection marches, 8 / 16 / 32 lights.
- **Granular scans only the chunks woken for it**, with a watch list for soil that soaks slowly. **Plants and animals autosave every 60 s** again: the clock counted only frames that got the world.

GPU frame, p50 in ms (M1 Pro on AC power, 3200x1800 output, `--bench-gpu-headless`, medians of 3 interleaved rounds, standing camera; "change" is the median of the paired differences):

| Scene | Before | After, `high` | Change | After, `medium` | Change |
|---|---|---|---|---|---|
| Woodland | 20.7 | 18.9 | -1.9 | **16.4** | -4.3 |
| Lake | 26.5 | 24.7 | -1.8 | 19.8 | -6.8 |
| Night, machines | 30.6 | 25.5 | -5.1 | 21.4 | -9.2 |
| Ruin | 19.2 | 17.5 | -1.8 | not measured | |

- Per pass at `high`: shadows 4.6 -> 0.5 ms in the woodland (p95 5.9 -> 5.1: a frame that redraws cascade 0 costs what it did), smoke 4.1 -> 1.7 ms at night. The frame gains less than the passes, because the GPU used to run the vertex work of the main pass under the shadow pass.
- **60 fps is not reached at `high`.** Bound: at render scale 0.25 the woodland's main pass still takes 4 to 5 ms, the vertex work of about 3.3 M triangles, which no change to the pixel shading can lower.
- Simulation: `granular` p50 **23.5 -> 22.6 ms** (3 live pairs, median difference -0.4 ms: no real gain). In the one pair with a visible window the whole tick was 58.4 -> 59.6 ms, about 0.75x speed. The other pairs ran behind a locked screen, where the hydro waits for the GPU (79.2 -> 65.2 ms), so their whole-tick numbers do not stand for play.

**Stage 2: smooth LOD transitions and a simulation in real time**
- **Chunks cross-fade between levels of detail** over 0.35 s with complementary dither patterns, so every pixel belongs to exactly one of the two meshes; chunks new at the horizon fade in the same way. Only fading chunks use the pipeline with the dither (`lod_fade.rs`).
- **All levels keep the same ground height:** the surface level of the mesher is set per level. The step from level 2 to 1 moved the ground by 0.46 voxels on average, now by 0.00 (RMS 0.64 -> 0.38); from 1 to 0 by 0.25, now 0.00.
- **The 144 m seam** eases in as chunks arrive instead of jumping, and the light on the outer ring blends to that of the far terrain.
- **Distant edits are meshed at a slower beat** (`edit_pacing.rs`; at once within 20 m). Landslides and rivers far away kept all mesh threads busy without end.
- **`granular` scans only the columns whose inputs changed** and wakes a neighbour only where an opened cell can reach it. The result is bit for bit that of a scan of everything (tested with 1, 5 and 8 threads, with and without weather).
- **The simulation computes on its own threads,** scheduled ahead of background work (`sim_pool.rs`).
- **Why the slope of seed 1 never rests:** the river undercuts its banks. In 500 ticks 53,545 grains slid and only 78 slid back; without hydro nothing moves, without erosion it dies out. So nothing was damped.

Live survival world, seed 1, ticks 900 to 1200 (AC power, 3 interleaved pairs; the screen was locked, so all frames were drawn offscreen):

| | Before | After | Median change |
|---|---|---|---|
| `granular` p50 (ms) | 26.2 / 21.3 / 22.8 | **3.0 / 3.4 / 4.5** | -18.3 |
| Whole tick p50 (ms) | 59.0 / 56.9 / 56.4 | **38.1 / 45.9 / 40.7** | -15.7 |
| Speed | 0.74 / 0.80 / 0.79 | **1.00 / 0.96 / 0.99** | +0.21 |

- Bound for `granular`: some 14,000 to 18,000 columns a tick at 0.8 us are 11 to 15 ms of CPU time, about 2 ms on 8 cores; 3.4 ms (median) is reached.
- GPU with a standing camera, so without fades (3 interleaved pairs, median change): woodland 17.0 -> 16.7 ms (-0.35), lake 22.7 -> 22.6 ms (0.0).

**Stage 3: multi-bounce occlusion, lightning and thunder, cirrus, rounded grass**
- **Occlusion with bounced light:** cavities keep the colour of their walls instead of going grey (`multi_bounce` in `smooth_gtao.wgsl`, a closed form in place of the usual cubic fit; no new G-buffer target).
- **Lightning** in superstorms and heavy rain, 80 to 350 m away every 6 to 18 s, from a fixed seed: a forked channel for 0.18 s with a second stroke, whose flash lights the clouds, rain, haze and ground. **Thunder** follows at 343 m/s, a crack within 180 m and a rumble beyond, both synthesised. `--set lightning_demo=1` (with `--set weather_rain=1`).
- **Cirrus** at 9 km behind the cumulus, drifting with the wind, lit by sun and moon, thickening to a dark veil in a storm (`cirrus_*` in `clouds.ron`).
- **Grass** with rounded normals on both faces, and gust bands that travel with the live wind (from 2.5 m/s).

GPU frame, p50 in ms (AC power, 3200x1800 output, `--bench-gpu-headless`, 3 interleaved pairs, medians; "change" is the median of the paired differences):

| Scene | Before | After | Change | Range of the pairs |
|---|---|---|---|---|
| Meadow, fair | 17.13 | 17.41 | +0.23 | +0.21 to +0.47 |
| Heavy rain, between strikes | 17.46 | 17.65 | +0.24 | +0.05 to +0.38 |
| Heavy rain, during a flash (0.18 s per strike) | 17.46 | 17.85 | +0.39 | +0.13 to +0.63 |

- The budget of 0.3 ms holds except in the frames of a flash. The passes account for +0.04 ms (composite) and +0.03 ms (clouds) in the meadow, against a bound of about 0.03 and 0.02 ms.
- **The cloud pass misses its 0.25 ms target:** 1.87 ms p50, of which 1.85 ms were there before this stage.

**Stage 4: a playable `packs/earth_2100`**
- **Machines guard the ruins:** `ruin_patrol_count` in `animals.ron` (default 0, so the bundled wilderness has none) posts them before the doorways within 400 m of a new world's start; 10 on seed 1. None stands where it could notice a player at the start.
- **Extreme weather in the HUD:** a `Heatwave`, `Superstorm` or `Drought` pill above an intensity of 0.1. The pack's extremes run at `severity_scale: 1.3`.
- **The sun of a heatwave costs water in the open:** the body sweats off what it absorbs; under a roof it does not.
- **Salvage** names what went into the pack: `Salvaged 1.5 kg iron ingot, 0.6 kg copper`.
- `--pack packs/earth_2100 --set earth2100_demo=1`: a ruin, a machine, a proximity sensor that sets off a beacon strobe, and a heatwave (`=2`: a superstorm).

### Far Terrain (Round 15)
- **Mountains with relief:** erosion gullies and ribs down every steep slope, ledges of tilted rock beds on the faces, and moss, moist hollows, scree and pale crests in place of one flat tone. All of it fades in from 170 to 420 m, so the seam at 144 m stays invisible.
- **Forests as a carpet of crowns** beyond the instanced trees, each crown with its own shade and autumn colour; needles stay green.
- **Valleys are darker than ridges:** the openness of the land is baked per ring into a texture channel nothing read, the gullies of the nearest ring into an unused byte. No extra GPU memory; the bake takes about 7 ms more (20 -> 27 ms, on the far terrain's own thread).
- **The old comb pattern on far cliffs is gone:** the repeating material tiles end 320 m out.
- **Paid for by leaner pipelines:** the first version cost +2.1 ms. Rings 1 to 3 now draw without the near shading and without `discard`, so hidden hills are never shaded.

GPU frame, p50 in ms (3200x1800 output, `--bench-gpu-headless`, interleaved pairs; medians, "change" is the median of the paired differences). **Measured on battery:** the power cable came off during the session. The main pass of the old build took the same 6.1 ms as on AC power shortly before.

| Scene | Before | After | Change | Main pass |
|---|---|---|---|---|
| Valley, forest and mountains (4 pairs) | 11.62 | 11.73 | **+0.11** | +0.11 |
| Bare rock slopes 150 to 400 m away filling the view (3 pairs) | 12.60 | 13.28 | **+0.73** | +0.80 |

- A fifth pair of the first scene is left out: another program had the GPU while the old build ran (27 ms).
- **The second scene misses the budget of 0.25 ms.** Beds and tones are about a third of it; the rest stays even when only the tilt of the normal is left.

### Real Terrain & Real Ruins (Round 16)
- **Real terrain in a data pack:** `terrain_dem.ron` and a 16-bit PNG replace the procedural relief, with real 0 m at the sea level of the world. A new world takes the extent of the model, and a cached plan is made again when the model changes. Worlds without the file are generated exactly as before.
- **Pinned ruins:** `pinned` in `structures.ron` puts ruins at given places on any dry ground, however steep, with footings that follow the slope and steps to a raised doorway. Trees, boulders and procedural ruins keep clear, and machines guard them like any other ruin.
- **`scripts/fetch_region.py`** makes both from the AWS elevation tiles and OpenStreetMap for any place.
- **`packs/tuscany_2100`:** 4 x 4 km of Monte Argentario with a summit of 364 m. Of the 220 most notable buildings of Porto Santo Stefano and its hills 216 stand (the others would be in water), 18 of them around the start, guarded by 11 machines. The pack has its own Mediterranean climate, scrub and rivers.
- **Screenshots and `--bench-gpu-headless` open no visible window** and never become the active app.

### Minimap & Open Sea (Round 17)
- **A minimap with the real map:** in `tuscany_2100` the top right corner shows the OpenStreetMap map of Monte Argentario with the player's arrow, `N`, the place and the height above the sea. `F2` cycles 600 m around the player, the whole world and off (`--set minimap=0|1|2`). It makes way for the machine panel while the inventory is open.
- **It lies exactly on the terrain:** `map.png` covers the square of `heightmap.png`, north (`-z`) up. Sea and land of the two agree on 98 % of the pixels (86 % and 89 % with either axis mirrored); a test keeps it so. `fetch_region.py --map-only` makes the map alone (30 tiles for 4 km), and `map_credit` in `pack.ron` is shown below it.
- **Every other world** gets a shaded relief with its waters, drawn from the world plan.
- **The sea goes on to the horizon** wherever it reaches the edge of a world: the lower half of the sky is an endless sea plane with the optics, reflections and haze of the far water. No geometry and no extra pass.
- `--set debug_ui=0` closes the debug panel for screenshots with a free camera.

GPU frame, p50 in ms (AC power, 3200x1800 output, `--bench-gpu-headless`, 3 interleaved pairs; "change" is the median of the paired differences):

| Scene | Main pass before | After | Change | Whole frame |
|---|---|---|---|---|
| Hillside above Porto Santo Stefano | 8.55 | 8.50 | -0.12 (pairs -0.21 to +0.15: noise) | -0.21 (noise) |
| Sky only | 0.263 | 0.273 | **+0.01** | -0.05 (noise) |
| 300 m above the coast, open sea over most of the picture | 0.263 | 0.371 | **+0.11** | +0.09 |

- **The last scene misses the budget of 0.05 ms.** The first version cost +0.26 ms there and +0.07 ms on a plain sky, because the longer shader slowed every pixel of the sky; hence the two half domes with a pipeline each.

### Sharp Architecture (Round 18)
**Stage 1: buildings with flat walls and square corners**
- **What was built looks built:** everything a player lays and every ruin (`PLACED_STATE_BIT`, now on all stamped masonry) is drawn as flat rectangles on its voxel faces, with corner occlusion, in the same mesh and pipelines as the ground. Natural ground stays the same smooth surface (`arch_mesher.rs` in `cw_render_smooth`).
- **Foundations close with the slope:** the ground runs on level into a wall and ends inside it; a test casts rays at the foot of a hut on a hillside and finds no gap.
- **Far ruins keep their shape:** walls stay about as thick as they are at every level of detail, and windows no longer melt into round holes.
- **Fewer triangles:** a flat wall takes less than an eighth of what it did.
- The recorded chunk hashes did not change (their test world holds no ruin). The hut of `hearth_demo` now also stands where grass grew; the 10 cm holes it left there had been hidden by the smooth surface.

GPU frame, p50 in ms (hillside above Porto Santo Stefano, AC power, 3200x1800 output, `--bench-gpu-headless`, 3 interleaved pairs; "change" is the median of the paired differences):

| | Before | After | Change | Range of the pairs |
|---|---|---|---|---|
| Whole frame | 20.82 | 19.84 | **-1.10** | -1.58 to -0.38 |
| Main pass | 14.36 | 13.82 | **-0.57** | -1.03 to -0.41 |

**Stage 2: Build Mode, buildings from pieces**
- **`Y` builds whole walls instead of voxels:** wall, doorway, window wall, floor slab, pillar, stairs and roof slope, in steps of 0.5 m. The seven pieces are data (`building_pieces.ron`), so a pack can change them or add its own.
- **Pieces meet without gaps:** the four turns of a wall are the four edges of a slab. A piece stands exactly on what was built, and on natural ground on a 0.2 m grid.
- **A translucent ghost shows the exact piece,** green when a click would stamp it and red when not; the strip at the bottom says why. It is drawn by the pass of the sculpting guides and costs nothing while Build Mode is closed. The voxel renderer has the strip but no ghost.
- **Mass is exact in survival:** only voxels that were free are paid for, plants that make way go into the pack, water is pushed aside, and a stamp that cannot be paid changes nothing. Flying builds for free.
- Pieces are ordinary placed voxels: they can be dug, shot and brought down. A test walks a body through the doorway and up the stairs.
- `--set build_demo=1` builds a cabin and holds the ghost of its next wall.

### Real Roads & Weathered Walls (Round 19)

**Stage 1: the real streets of the map are in the terrain**
- **`roads.ron` of a pack:** the OSM `highway` ways of the square (secondary, tertiary, residential, unclassified, service, track, path, footway) as polylines in metres, each with a kind (`Paved`, `Track`, `Footpath`), a width (4.5 / 2.8 / 1.5 m), a roadbed and a shoulder material. `scripts/fetch_region.py` writes it (`--roads-only`: nothing else), simplified to 2 m (Douglas–Peucker): `packs/tuscany_2100/roads.ron` is 195 KB, 940 pieces, 165 km. Validation refuses unknown materials and impossible numbers; a world whose data has no file has no roads at all (`RoadRegistry::load_optional_bundled`).
- **O(1) per chunk:** the runs between the points of every polyline are indexed in a 64 m grid when the generator is built, so a chunk tests only the few that can reach it, in file order; chunk order and thread count cannot change a voxel. The top two surface voxels (one at the worn rim) become the roadbed and the outer fifth of the width gives way to the shoulder material in organic clumps, so a road is a weathered ribbon and not a clean stripe. Water and the footprints of ruins keep their own ground.
- **The corridor stays open:** trees keep their crown radius plus 0.8 m off it, boulders their radius plus 0.5 m, and the plant cover on the bed is cleared. A chunk that holds either bed row stamps its share, so the two-voxel bed runs on across the 3.2 m chunk border.
- **Procedural worlds are untouched:** with no `roads.ron` every test short-circuits and `chunk_content_hashes_match_the_recorded_values` still matches. The real town has its streets now (a test walks the columns of a street in the middle of Porto Santo Stefano and finds the roadbed).

**Stage 2: large walls stop looking tiled**
- **`wall_breakup` in `smooth_terrain.wgsl`:** three world-space octaves (about 3 m and 8 m, plus stain bands in the height whose phase moves with the horizontal position) drive ±12 % warm/cool albedo and ±0.08 roughness on steep, near faces: ruin shells, player cabins and cliffs lose the printed grid of the photoscan tile and gain the damp bands and dusty patches of old stone. Pure ALU — three value-noise lattices, no texture fetch and no new binding — with an early return where the share is zero, so level ground pays nothing and the Metal register budget is unchanged.

### Stealth, Salvage & the Wired EMP (Round 20)

**Stage 1: machines see, and remember**
- **Line of sight in the voxels:** a hostile unit notices the player only within `detect_range_m` *and* with a clear sight line between their eyes (`0.85` of the body height) and the player's (`1.55 m`). It is a 3D voxel walk (`cw_voxel::raycast`), so a ruin wall, a barricade or a hillside hides; a window, a doorway, water and foliage do not. Unloaded chunks read as air, exactly as they do to the ground probe, so what an animal can walk through it can see through.
- **Aggro memory:** seeing the player refreshes where it last saw them and four seconds of memory. Behind cover it walks to that spot, **never to the player's hidden position**, and never strikes what it cannot see: a hit needs the live player in range *and* in sight that tick. When the memory runs out the spot is forgotten and the unit goes back to its patrol. A player behind a wall from the start is never noticed at all.
- **Tests:** open ground (it closes in and strikes), a solid wall (it wanders past and strikes nothing), a window in that wall (it sees through and strikes), and cover taken mid-fight (no strike behind the wall, aggro gone two seconds after the memory is spent). Both new fields are in the save with `#[serde(default)]`, so older worlds load and simply never aggroed.

**Stage 2: what the ruins hold**
- **`salvage_caches.ron`** names the kinds of crate (a toolbox, a heap of scrap, a bundle of wiring, a half-buried chest), the solid each is drawn of and the masses it gives, in kilograms. `cw_data::SalvageCacheRegistry::resolve` turns them into ids and milligrams, so no material is named in Rust.
- **One crate per ruin, deterministically:** the app asks the world plan for the ruins around the player and hashes each footprint, floor, doorway and rule into a key (FNV-1a); the key picks the kind of crate and puts it a stride inside the doorway, on the floor. The same seed places the same crates, and a picked ruin stays empty (`salvage_caches.ron` in the world directory, set aside rather than overwritten when unreadable).
- **Seen and picked:** a crate is a 0.64 m box of its own material (12 triangles, drawn by the pass that draws the micro-devices, so it is lit, shadowed and culled like everything else). Aiming at it within 3 m shows `[E] Scavenge <name>`; `E` or `H` gives the exact masses to the inventory, plays the rustle, tells what was salvaged and saves. A test walks a real `earth_2100` world and finds every crate inside the walls of its own ruin, on its floor.

**Stage 3: thin pieces for the first night**
- **`thin_wall`, `barricade`, `thin_floor`** join the seven pieces in `building_pieces.ron`: one voxel (10 cm) thick instead of three, so a wall of the same face costs a third of the stone (a limestone `thin_wall` is 1,040 kg against the wall's 3,120 kg, and the waist-high 1.0 m `barricade` 520 kg), and the barricade is cover the new sight lines respect.

**Stage 4: a trap that fires by itself**
- **`Blueprint::EmpDischarge`** (`EMP emitter`): 5.4 m of heater element wound through the block above a ceramic base between two conductor terminals — 0.55 ohm, 21 A and 246 W on 12 V, settling near 660 K, never glowing. It appears in the Workbench list like any other circuit.
- **Pulses:** a device with an `emp_range_m` (8 m) that is energized (over 1 W, fuse closed, not open) fires an `EmpPulse` once per 8 s; `MicroDeviceWorld::take_emp_pulses` hands them over and the books are unchanged (a pulse is a signal). Saves keep the reach and the rest of the cooldown; older saves load and fire nothing.
- **The trap:** a `ProximitySensor` wired in series with the emitter on the bench battery is armed against the machines of the world. A pulse stuns every mechanical body within its reach (`apply_damage(id, 0, true)`), flashes a spark, cracks with `SfxKind::EmpFire` and tells the player how many it caught. Tests: the sensor opens and closes the circuit, the books close, the save round-trips, and a hound that walks up to a wired emitter is stunned.

---

## Known Open Loops & Future Candidates
- **A stone window wall is still heavy in survival:** 2,028 kg of limestone at full thickness, which is what the new thin pieces are for. A way to build from a stockpile would help more than thinner pieces.
- The roof has no piece that closes the triangle of a gable.
- **Logs of felled trees carry the placed mark** and are now drawn as blocks once they lie still. A mark of their own would let them stay round.
- **Ruins in chunks that were changed and saved before Round 18 carry no mark** and stay rounded; new worlds and untouched chunks are sharp.
- The sandstone scan repeats visibly on large flat walls; before, the uneven surface hid it.
- **Land still ends in a straight cut at the edge of a world**, and so does shallow water: the sea beyond is deep, so off a coast that crosses the edge the turquoise stops at a line. The sea beyond the edge has no ripples close by either. A real map also ends there.
- The map has 3.9 m per pixel (1024 pixels for 4 km), so street names look a little soft in the near view of the minimap.
- The sea bed of a fetched region is made up (the elevation tiles are flat at 0 m there), and so are most building heights. Footprints are the bounding boxes of the real ones, turned to the axes of the world.
- The frames of `--bench-gpu-headless` in the Lab hold only about 22 GPU timings out of 120; the build before Round 16 does the same.
- **Rock slopes in the nearest far ring cost +0.73 ms** when they fill the view (Round 15). Tuning the arithmetic did not help; the next design to try is baking the tilted normal and the tones of ring 0 into its textures. The Round 15 numbers should also be repeated on AC power.
- **The cloud pass takes 1.85 ms p50** in fair weather at 3200x1800, far over the 0.25 ms once aimed for. Shaving samples will not get there; it needs a cheaper design (a lower march resolution, or a march spread over more frames).
- **The thunder has only been checked by numbers** (length, level, spectrum, delay), not by ear.
- The lightning strikes the terrain of the world plan, not trees or buildings, sets nothing on fire and harms nobody.
- **The simulation has little headroom at 1.0x in the seed 1 survival world.** Tick p50 is 38 to 46 ms against a deadline of 50 ms and p95 about 60 ms, so a busy stretch still falls behind for a while (0.96x in one of three runs). `fluid3d` (16 to 18 ms) and `hydro` (10 to 18 ms) are now the largest parts.
- **The river of seed 1 keeps eating its banks.** The landslides that never end there are erosion undercutting steep soil, not a fault of `granular`. If it should come to rest, that is a question of erosion rates and bank strength in the data.
- **60 fps at `high` needs less geometry, not cheaper pixels:** culling hidden regions, or clusters with their own level of detail, for the 2.3 M terrain triangles in view.
- **Water surfaces and shadows still change their level of detail in one frame;** only the terrain cross-fades. Steep cliffs can still differ in outline between the voxel terrain and `far_mesh`, whose grid is too coarse for an overhang: the seam now eases between the two, it does not add the missing shape.
- The waterline shading misses its 0.1 ms budget where a lake bed fills the view (+0.53 ms, see the `cw_render_smooth` README). Half of that is the larger terrain shader: a separate pass over the bed, or shading it in the water pass, would be the next design to try.
- Waterline effects need the hydro grid: the Lab has none, so it shows no wet band, algae or caustics. Logs and plants in the water do not get them either.
- Plants pushed aside by an actor use its current position for their previous one, so their motion vectors miss the actor's own movement.
- Machines guard the ruins of **new** `earth_2100` worlds only, within 400 m of the start; older saves and ruins farther out have none. They now need a clear sight line, but they have no pathfinding: behind enough cover they walk into the wall they last saw the player through.
- **Every ruin of the plan holds a crate:** a walk through the 216 real ruins of Tuscany 2100 passes a few kilograms of metal at each. How often a ruin holds one is not in the data yet, and the ruin's own key alone decides the kind (two ruins may hold the same chest).
- Crate boxes are drawn wherever the plan has a ruin within 64 m, without asking whether its chunk is streamed in: at the edge of the loaded world a crate can appear before its walls do.
- **The EMP trap fires at its own coil's power**, not at a capacitor's stored charge: the emitter is a resistor to the solver, so its pulse costs the books nothing and its 660 K coil is the only heat it makes.
- The sun of a heatwave asks for a roof: the shade of trees and walls does not count. The heat of the air itself is as strong indoors unless the atmosphere cools it.
- Projectile craters remove their mass from the world, and a thrown stone is gone (`ImpactKind::Voxel::carved_voxels` lists what was carved, for rubble later); falling debris is not hit by projectiles.
- Wood laid before Round 11 Stage 5 carries no placed mark and stays invisible in the smooth renderer until it is laid again.
- Expand `assets/data/` scientific catalog (more plant/tree species inspired by MIT `ProcThreeTree`, minerals/alloys, chemistry chains, fauna).
