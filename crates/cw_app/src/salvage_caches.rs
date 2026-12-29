//! Salvage caches in the ruins (R20): a crate of scrap in every ruin of the world, picked up with
//! `E` or `H` for the metal it holds, and what a world has already given up.
//!
//! **Where the crates stand.** The ruins are the world plan's ([`super::world`] builds them from
//! `structures.ron` and the OSM footprints), so the crates are theirs too: for each ruin the app
//! takes its deterministic key, its floor and the column of its doorway, and puts one crate a step
//! inside that doorway (`Ruin::cache_m`). The same seed and plan therefore place the same crates,
//! and a ruin that was already looted keeps its empty spot.
//!
//! **What a crate holds.** `assets/data/salvage_caches.ron` names the kinds of crate, the material
//! each is drawn of and the masses it gives; the key of the ruin picks the kind
//! ([`cw_data::kind_for_key`]). Nothing here names a material.
//!
//! **What is drawn.** A crate is a box of its own material, baked once per kind
//! ([`MicroMesh`]) and handed to the smooth renderer as one more device instance of the micro
//! pass, so it is lit and shadowed like everything else and costs nothing while no ruin is in
//! view.
//!
//! **What is kept.** `salvage_caches.ron` in the world directory lists the keys of the collected
//! crates, in the pattern of the other world files ([`world_files`]): a file that cannot be read is
//! set aside rather than overwritten.

use crate::audio::Cue;
use crate::survival::SharedPlayer;
use crate::world_files;
use cw_audio::SfxKind;
use cw_core::consts::VOXEL_SIZE_M;
use cw_core::glam::DVec3;
use cw_data::{MaterialRegistry, ResolvedSalvageCache, SalvageCacheRegistry, kind_for_key};
use cw_render_smooth::{MicroDeviceInstance, MicroDeviceMesh};
use cw_sim_industry::{MICRO_DIM, MicroGrid, MicroMesh, bake_micro_mesh};
use cw_worldgen::{PlanChunkSource, StructureSite};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The save next to the world's other files.
pub const SAVE_FILE: &str = "salvage_caches.ron";
/// How near the eye a crate is picked up, m.
pub const REACH_M: f64 = 3.0;
/// How far off the line of the crosshair a crate may stand to be the one aimed at, m.
const AIM_M: f64 = 0.7;
/// How far around the player the ruins are looked up, m.
const LOOK_RADIUS_M: f32 = 48.0;
/// How far one must walk before the ruins around are looked up again, m.
const LOOK_AGAIN_M: f64 = 8.0;
/// How far a crate is drawn, m.
const DRAW_RADIUS_M: f64 = 64.0;
/// Edge of a cell of the crate's grid, m: 32 of them make the 0.64 m box.
const CRATE_CELL_M: f32 = 0.02;
/// How far above the floor of its ruin a crate stands, m.
const CRATE_LIFT_M: f64 = 0.02;
/// How far inside the doorway of a ruin a crate stands, m.
const CRATE_INSET_M: f64 = 1.2;
/// How long the outcome of a scavenging stays on the screen, s.
const STATUS_S: f64 = 3.0;

/// The collected crates of a world (`salvage_caches.ron`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SalvageCachesSave {
    /// The ruins whose crate was collected, by their deterministic key, in the order of picking.
    pub looted: Vec<u64>,
}

impl SalvageCachesSave {
    /// The save as RON text.
    pub fn to_ron(&self) -> anyhow::Result<String> {
        Ok(ron::ser::to_string_pretty(
            self,
            ron::ser::PrettyConfig::new(),
        )?)
    }

    /// Parses RON text.
    pub fn from_ron(text: &str) -> anyhow::Result<Self> {
        Ok(ron::from_str(text)?)
    }
}

/// What decides where the crate of a ruin stands: its key, its footprint in voxels, the voxel row
/// of its floor and the column of its doorway (none for a ruin without one).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ruin {
    /// Deterministic key of the ruin in this world, and of its crate in the save.
    pub key: u64,
    /// Voxel column of the lowest corner of the footprint.
    pub min_xz: (i32, i32),
    /// Extent of the footprint in voxels.
    pub size_xz: (i32, i32),
    /// Voxel row of the floor surface.
    pub floor_j: i32,
    /// Voxel column in the middle of the doorway.
    pub entrance_xz: Option<(i32, i32)>,
}

impl Ruin {
    /// The footprint of `site`, with the key that names its crate.
    pub fn of(site: &StructureSite) -> Self {
        let mut ruin = Self {
            key: 0,
            min_xz: site.min_xz,
            size_xz: site.size_xz,
            floor_j: site.floor_j,
            entrance_xz: site.entrance_xz,
        };
        ruin.key = ruin.mixed_key(site.rule);
        ruin
    }

    /// The key of the ruin: the FNV-1a of its place, size, floor, doorway and rule, so that it is
    /// the same in every run of a world and different between ruins.
    fn mixed_key(&self, rule: Option<usize>) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut feed = |v: i64| {
            for b in v.to_le_bytes() {
                h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
            }
        };
        feed(i64::from(self.min_xz.0));
        feed(i64::from(self.min_xz.1));
        feed(i64::from(self.size_xz.0));
        feed(i64::from(self.size_xz.1));
        feed(i64::from(self.floor_j));
        feed(
            self.entrance_xz
                .map_or(-1, |(x, z)| (i64::from(z) << 32) | i64::from(x)),
        );
        feed(rule.map_or(-1, |r| r as i64));
        h
    }

    /// Where its crate stands, world metres: a step inside the doorway and on the floor, or in the
    /// middle of the interior when the ruin has no door.
    pub fn cache_m(&self) -> DVec3 {
        let voxel_m = f64::from(VOXEL_SIZE_M);
        let middle = (
            f64::from(self.min_xz.0) + 0.5 * f64::from(self.size_xz.0),
            f64::from(self.min_xz.1) + 0.5 * f64::from(self.size_xz.1),
        );
        let (x, z) = match self.entrance_xz {
            Some((ex, ez)) => {
                let (ex, ez) = (f64::from(ex) + 0.5, f64::from(ez) + 0.5);
                let (dx, dz) = (middle.0 - ex, middle.1 - ez);
                let distance = dx.hypot(dz);
                // Never past the middle of the ruin, however small it is.
                let step_v = (CRATE_INSET_M / voxel_m).min(distance);
                if distance > 1.0e-9 {
                    (ex + dx / distance * step_v, ez + dz / distance * step_v)
                } else {
                    (ex, ez)
                }
            }
            None => middle,
        };
        DVec3::new(
            x * voxel_m,
            f64::from(self.floor_j + 1) * voxel_m + CRATE_LIFT_M,
            z * voxel_m,
        )
    }
}

/// One crate of the world: the ruin's key, where it stands and which kind of crate it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cache {
    /// Key of the ruin that holds it.
    pub key: u64,
    /// Where it stands, world metres (the middle of its foot).
    pub pos_m: DVec3,
    /// Index of its kind in `salvage_caches.ron`.
    pub kind: usize,
}

/// The caches around the player and what was collected of a world.
pub struct SalvageCacheTool {
    caches: Vec<ResolvedSalvageCache>,
    /// One drawable box per kind of crate.
    meshes: Vec<Arc<MicroDeviceMesh>>,
    save_path: Option<PathBuf>,
    looted: BTreeSet<u64>,
    /// The crates of the ruins last looked up, in ruin order.
    near: Vec<Cache>,
    looked_at: Option<DVec3>,
    status: String,
    status_left_s: f64,
    /// What there is to hear of the scavenging, until the app plays it.
    pub cues: Vec<Cue>,
}

impl Default for SalvageCacheTool {
    fn default() -> Self {
        Self {
            caches: Vec::new(),
            meshes: Vec::new(),
            save_path: None,
            looted: BTreeSet::new(),
            near: Vec::new(),
            looked_at: None,
            status: String::new(),
            status_left_s: 0.0,
            cues: Vec::new(),
        }
    }
}

impl SalvageCacheTool {
    /// The caches of the data pack, drawn, and the collected ones of the world in `dir` (nothing is
    /// saved without a directory). A file that cannot be read is set aside, not overwritten.
    pub fn new(registry: &MaterialRegistry, dir: Option<&Path>) -> Self {
        let save_path = dir.map(|d| d.join(SAVE_FILE));
        let mut tool = Self {
            save_path,
            ..Self::default()
        };
        let loaded = SalvageCacheRegistry::load_bundled()
            .map_err(anyhow::Error::from)
            .and_then(|file| Ok(file.resolve(registry)?));
        tool.caches = match loaded {
            Ok(caches) => caches,
            Err(e) => {
                tracing::error!("no salvage caches: {e:#}");
                Vec::new()
            }
        };
        tool.meshes = (0..tool.caches.len())
            .filter_map(|k| tool.crate_mesh(k, registry))
            .collect();
        if let Some(path) = tool.save_path.clone() {
            world_files::load_or_set_aside(&path, |text| {
                let save = SalvageCachesSave::from_ron(text)?;
                tracing::info!(looted = save.looted.len(), "salvage caches loaded");
                tool.looted = save.looted.into_iter().collect();
                Ok(())
            });
        }
        tool
    }

    /// Whether a world has any cache at all.
    pub fn is_empty(&self) -> bool {
        self.caches.is_empty()
    }

    /// The kind of crate `kind` of the data.
    pub fn cache(&self, kind: usize) -> Option<&ResolvedSalvageCache> {
        self.caches.get(kind)
    }

    /// The ruins whose crates are not collected yet, of `ruins`, in the order given.
    fn caches_of(&self, ruins: &[Ruin]) -> Vec<Cache> {
        let kinds = self.caches.len();
        ruins
            .iter()
            .filter(|ruin| kinds > 0 && !self.looted.contains(&ruin.key))
            .map(|ruin| Cache {
                key: ruin.key,
                pos_m: ruin.cache_m(),
                kind: kind_for_key(ruin.key, kinds),
            })
            .collect()
    }

    /// Looks up the ruins around `at_m` for their crates, now and then (the player has to walk a
    /// few metres for another look).
    pub fn look(&mut self, source: &PlanChunkSource, at_m: DVec3) {
        if self.is_empty() {
            return;
        }
        if let Some(at) = self.looked_at
            && (at - at_m).with_y(0.0).length() < LOOK_AGAIN_M
        {
            return;
        }
        self.looked_at = Some(at_m);
        let corner = |sign: f64| {
            let r = sign * f64::from(LOOK_RADIUS_M);
            ((at_m.x + r) as f32, (at_m.z + r) as f32)
        };
        let sites = source.structures_in_area(corner(-1.0), corner(1.0));
        let ruins: Vec<Ruin> = sites.iter().map(Ruin::of).collect();
        self.near = self.caches_of(&ruins);
        tracing::debug!(
            ruins = ruins.len(),
            crates = self.near.len(),
            "ruins looked up"
        );
    }

    /// The crate aimed at from `eye_m` along `dir`, if one stands within reach and on the line.
    pub fn aimed(&self, eye_m: DVec3, dir: DVec3) -> Option<Cache> {
        let length = dir.length();
        if !(length.is_finite() && length > 0.0) {
            return None;
        }
        let dir = dir / length;
        self.near
            .iter()
            .filter_map(|cache| {
                // The middle of the box, which stands `CRATE_SIZE_M` high.
                let centre = cache.pos_m + DVec3::Y * f64::from(0.5 * crate_size_m());
                let to = centre - eye_m;
                let along = to.dot(dir);
                if !(0.0..=REACH_M).contains(&along) {
                    return None;
                }
                let off = (to - dir * along).length();
                (off <= AIM_M).then_some((along, *cache))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.key.cmp(&b.1.key)))
            .map(|(_, cache)| cache)
    }

    /// Collects `cache`: its mass goes to `player`, the ruin is marked looted and the file written.
    pub fn collect(&mut self, cache: Cache, player: &SharedPlayer, registry: &MaterialRegistry) {
        let Some(kind) = self.caches.get(cache.kind) else {
            return;
        };
        let name = kind.def.display_name.clone();
        let mut parts = Vec::with_capacity(kind.drops.len());
        for &(material, mg) in &kind.drops {
            player.receive(material, mg);
            let what = registry
                .get(material)
                .map_or("scrap", |m| m.display_name.as_str());
            parts.push(format!(
                "{:.2} kg {}",
                mg as f64 / 1.0e6,
                what.to_lowercase()
            ));
        }
        tracing::info!(ruin = cache.key, what = name, "salvage cache collected");
        self.looted.insert(cache.key);
        self.near.retain(|c| c.key != cache.key);
        self.say(format!("{name}: {}", parts.join(", ")));
        self.cues.push(Cue::at(SfxKind::HarvestRustle, cache.pos_m));
        self.save();
    }

    /// Writes the collected crates (persistent worlds only). An empty file is written only when
    /// there is one already.
    pub fn save(&mut self) {
        let Some(path) = self.save_path.as_deref() else {
            return;
        };
        if self.looted.is_empty() && !path.exists() {
            return;
        }
        let save = SalvageCachesSave {
            looted: self.looted.iter().copied().collect(),
        };
        let written = save
            .to_ron()
            .and_then(|text| world_files::write(path, &text));
        if let Err(e) = written {
            tracing::error!("cannot save {}: {e:#}", path.display());
        }
    }

    fn say(&mut self, text: String) {
        self.status = text;
        self.status_left_s = STATUS_S;
    }

    /// Shows what was scavenged under the crosshair for a moment.
    pub fn hud(&mut self, ctx: &egui::Context, dt_s: f64) {
        if self.status_left_s <= 0.0 {
            return;
        }
        self.status_left_s -= dt_s;
        cw_ui::crosshair_toast(ctx, "salvage_cache", &self.status);
    }

    /// Draws the crates near `eye_m`: one device instance per unlooted box in view range, of the
    /// material the data gives its kind.
    pub fn append_instances(&self, eye_m: DVec3, out: &mut Vec<MicroDeviceInstance>) {
        for cache in &self.near {
            let Some(mesh) = self.meshes.get(cache.kind) else {
                continue;
            };
            if cache.pos_m.distance(eye_m) > DRAW_RADIUS_M {
                continue;
            }
            out.push(MicroDeviceInstance {
                id: draw_id(cache.key),
                pos_m: cache.pos_m,
                // A quarter turn from the key's low bits: no two crates lie alike.
                yaw_rad: (cache.key % 4) as f32 * std::f32::consts::FRAC_PI_2,
                scale_m: crate_size_m(),
                mesh: Arc::clone(mesh),
                glow: Vec::new(),
                lumens: 0.0,
                blown: false,
            });
        }
    }

    /// The drawable box of the kind of crate `kind`, baked once from a grid of its material.
    fn crate_mesh(&self, kind: usize, registry: &MaterialRegistry) -> Option<Arc<MicroDeviceMesh>> {
        let material = self.caches.get(kind)?.crate_material;
        let mut grid = MicroGrid::new(CRATE_CELL_M).ok()?;
        let edge = u8::try_from(MICRO_DIM).ok()?;
        grid.fill_box((0, 0, 0), (edge, edge, edge), Some(material));
        let baked: MicroMesh = bake_micro_mesh(&grid, registry);
        let mesh = MicroDeviceMesh::build(
            grid.content_hash(),
            baked
                .vertices
                .iter()
                .map(|v| (v.position_m, v.normal, v.material)),
            baked.indices.clone(),
            baked.bounds_m,
            CRATE_CELL_M * MICRO_DIM as f32,
            registry,
        );
        Some(Arc::new(mesh))
    }
}

/// World size of a crate, m.
fn crate_size_m() -> f32 {
    CRATE_CELL_M * MICRO_DIM as f32
}

/// The id a crate takes in the pass that draws the micro-components: it shares the pass with the
/// placed devices and nothing else.
fn draw_id(key: u64) -> u32 {
    (key >> 32) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_game::MG_PER_KG;

    fn materials() -> Arc<MaterialRegistry> {
        Arc::new(MaterialRegistry::load_bundled().expect("materials"))
    }

    /// A ruin of the given footprint and doorway.
    fn ruin(min_xz: (i32, i32), size_xz: (i32, i32), entrance_xz: Option<(i32, i32)>) -> Ruin {
        Ruin {
            key: 0,
            min_xz,
            size_xz,
            floor_j: 40,
            entrance_xz,
        }
    }

    #[test]
    fn a_crate_stands_a_step_inside_the_doorway_on_the_floor() {
        // A 4 x 3 m ruin with its door in the middle of the south wall.
        let door = ruin((-60, -40), (40, 30), Some((-40, -40)));
        let at = door.cache_m();
        let voxel_m = f64::from(VOXEL_SIZE_M);
        // On the floor of the ruin, a little above it.
        assert!((at.y - (41.0 * voxel_m + CRATE_LIFT_M)).abs() < 1.0e-9);
        // Inside the footprint, and a stride in from the doorway: not in its wall.
        assert!(at.x > -6.0 && at.x < -2.0, "{at:?}");
        assert!(at.z > -3.0 && at.z < -1.0, "{at:?}");
        // The same ruin, the same spot; another ruin, another spot.
        assert_eq!(door.cache_m(), at);
        assert_ne!(
            door.cache_m(),
            ruin((0, 0), (40, 30), Some((20, 0))).cache_m()
        );
        // A ruin without a door keeps its crate in the middle of the interior.
        let keep = ruin((0, 0), (40, 30), None).cache_m();
        assert!((keep.x - 20.0 * voxel_m).abs() < 1.0e-9);
        assert!((keep.z - 15.0 * voxel_m).abs() < 1.0e-9);
        // A ruin too small for a stride still keeps the crate inside its walls.
        let shed = ruin((0, 0), (3, 3), Some((0, 0))).cache_m();
        assert!(shed.x <= 1.5 * voxel_m + 1.0e-9 && shed.z <= 1.5 * voxel_m + 1.0e-9);
    }

    #[test]
    fn the_key_of_a_ruin_names_the_same_crate_in_every_run() {
        let a = ruin((-60, -40), (40, 30), Some((5, -40)));
        let mut b = a;
        b.key = a.mixed_key(Some(2));
        let mut c = a;
        c.key = a.mixed_key(Some(3));
        assert_ne!(b.key, c.key, "the rule is part of the key");
        assert_eq!(
            b.key,
            ruin((-60, -40), (40, 30), Some((5, -40))).mixed_key(Some(2))
        );
        // A metre of footprint is a different ruin, and another key.
        let moved = ruin((-60, -39), (40, 30), Some((5, -40)));
        assert_ne!(moved.mixed_key(None), a.mixed_key(None));
    }

    /// The ruins of a small world of the `earth_2100` pack, only denser, and the middle of it.
    fn ruined_world(materials: &MaterialRegistry) -> (PlanChunkSource, f32) {
        const EDGE_M: f32 = 1536.0;
        let data = cw_worldgen::WorldgenData::load_bundled(materials).expect("worldgen data");
        let cfg = cw_worldgen::WorldConfig {
            seed: 7,
            size_m: (EDGE_M, EDGE_M),
            ..Default::default()
        };
        let plan = cw_worldgen::WorldPlan::generate(&cfg, materials, &data).expect("plan");
        let file = cw_data::assets_dir()
            .join("../packs/earth_2100")
            .join("structures.ron");
        let mut ruins = cw_data::StructureRegistry::load_file(&file, materials).expect("ruins");
        // This small world is mostly slopes, where nothing is built.
        for rule in &mut ruins.rules {
            rule.density_per_km2 *= 4.0;
        }
        let source = PlanChunkSource::new(Arc::new(plan), materials, &data)
            .and_then(|s| s.with_structures(&ruins, materials))
            .expect("source");
        (source, EDGE_M)
    }

    #[test]
    fn every_crate_of_a_real_world_stands_inside_its_ruin_and_on_its_floor() {
        let mats = materials();
        let (source, edge_m) = ruined_world(&mats);
        let sites = source.structures_in_area((0.0, 0.0), (edge_m, edge_m));
        assert!(sites.len() > 3, "{} ruins", sites.len());
        let tool = SalvageCacheTool::new(&mats, None);
        let ruins: Vec<Ruin> = sites.iter().map(Ruin::of).collect();
        let caches = tool.caches_of(&ruins);
        assert_eq!(caches.len(), ruins.len(), "one crate per ruin");
        let keys: BTreeSet<u64> = ruins.iter().map(|r| r.key).collect();
        assert_eq!(keys.len(), ruins.len(), "every ruin has a key of its own");
        let voxel_m = f64::from(VOXEL_SIZE_M);
        for (cache, site) in caches.iter().zip(&sites) {
            let (x, z) = (
                (cache.pos_m.x / voxel_m).floor() as i32,
                (cache.pos_m.z / voxel_m).floor() as i32,
            );
            let wall = cw_worldgen::StructureSite::WALL_VOXELS;
            assert!(
                site.contains_xz(x, z),
                "{cache:?} stands in {}",
                site.min_xz.0
            );
            // Inside the walls and not in them, on the floor of the ruin.
            assert!(
                (site.min_xz.0 + wall..site.min_xz.0 + site.size_xz.0 - wall).contains(&x)
                    && (site.min_xz.1 + wall..site.min_xz.1 + site.size_xz.1 - wall).contains(&z),
                "{cache:?} in {:?} of {} voxels",
                site.min_xz,
                site.size_xz.0
            );
            let floor_m = f64::from(site.floor_j + 1) * voxel_m;
            assert!(
                (cache.pos_m.y - floor_m - CRATE_LIFT_M).abs() < 1.0e-9,
                "{cache:?} vs {floor_m} m"
            );
            assert!(cache.kind < tool.caches.len());
        }
        // The same world again: the same crates.
        let again: Vec<Cache> = sites
            .iter()
            .map(Ruin::of)
            .map(|r| Cache {
                key: r.key,
                pos_m: r.cache_m(),
                kind: kind_for_key(r.key, tool.caches.len()),
            })
            .collect();
        assert_eq!(again, caches);
    }

    #[test]
    fn looting_a_crate_gives_exactly_the_mass_of_the_data_and_keeps_it_looted() {
        let mats = materials();
        let dir = std::env::temp_dir().join(format!("cw_caches_app_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let mut tool = SalvageCacheTool::new(&mats, Some(&dir));
        assert!(!tool.is_empty());
        let player = SharedPlayer::new(crate::survival::test_player(&mats));
        let mut door = ruin((-60, -40), (40, 30), Some((5, -40)));
        door.key = door.mixed_key(Some(0));
        let caches = tool.caches_of(&[door]);
        assert_eq!(caches.len(), 1);
        let cache = caches[0];
        let kind = tool.cache(cache.kind).expect("a kind of crate").clone();
        tool.near = caches;
        assert_eq!(
            tool.aimed(cache.pos_m + DVec3::Y * 1.5, DVec3::NEG_Y),
            Some(cache)
        );
        assert_eq!(tool.aimed(cache.pos_m + DVec3::Y * 1.5, DVec3::X), None);
        assert!(
            tool.aimed(cache.pos_m + DVec3::Y * (1.5 + REACH_M), DVec3::NEG_Y)
                .is_none()
        );
        tool.collect(cache, &player, &mats);
        assert_eq!(tool.cues.len(), 1);
        assert!(tool.status.contains(&kind.def.display_name));
        for &(material, mg) in &kind.drops {
            assert_eq!(
                player.tool().carried_mg(material),
                mg,
                "{}",
                mats.get(material).map_or("?", |m| m.name.as_str())
            );
            let kg = mg as f64 / MG_PER_KG;
            assert!(tool.status.contains(&format!("{kg:.2} kg")));
        }
        // The crate is gone, and stays gone through a reload of the file.
        assert!(tool.caches_of(&[door]).is_empty());
        let reloaded = SalvageCacheTool::new(&mats, Some(&dir));
        assert_eq!(reloaded.looted.len(), 1);
        assert!(reloaded.caches_of(&[door]).is_empty());
        // Another ruin still holds its crate.
        let mut other = ruin((0, 0), (40, 30), Some((5, 0)));
        other.key = other.mixed_key(Some(1));
        assert_eq!(reloaded.caches_of(&[door, other]).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_crate_is_drawn_as_one_box_of_its_material_near_the_player() {
        let mats = materials();
        let mut tool = SalvageCacheTool::new(&mats, None);
        assert!((crate_size_m() - 0.64).abs() < 1.0e-6, "{}", crate_size_m());
        for kind in 0..tool.caches.len() {
            let mesh = tool.meshes.get(kind).expect("a crate mesh");
            assert_eq!(mesh.triangle_count(), 12, "six faces, greedy merged");
            assert!(
                mesh.slot_materials
                    .contains(&tool.caches[kind].crate_material)
            );
            assert!(mesh.radius > 0.5, "{}", mesh.radius);
        }
        // Two crates near the eye are drawn, one far away is not, and a looted one never is.
        let mut near = ruin((-60, -40), (40, 30), Some((-40, -40)));
        near.key = near.mixed_key(Some(0));
        let far = ruin((600, 600), (40, 30), Some((620, 600)));
        let far = Ruin {
            key: near.mixed_key(Some(1)),
            ..far
        };
        assert_ne!(near.key, far.key);
        tool.near = tool.caches_of(&[near, far]);
        // Standing by the crate, at the height of its lid.
        let eye = DVec3::new(-4.0, tool.near[0].pos_m.y + 1.2, -2.0);
        let mut drawn = Vec::new();
        tool.append_instances(eye, &mut drawn);
        assert_eq!(drawn.len(), 1, "{drawn:?}");
        assert!((drawn[0].scale_m - crate_size_m()).abs() < 1.0e-6);
        assert!(drawn[0].lumens == 0.0 && drawn[0].glow.is_empty());
        assert!((drawn[0].pos_m - tool.near[0].pos_m).length() < 1.0e-9);
        // Aimed at from above, within reach.
        assert_eq!(
            tool.aimed(
                eye,
                (tool.near[0].pos_m + DVec3::Y * 0.32 - eye).normalize()
            ),
            Some(tool.near[0])
        );
    }

    #[test]
    fn a_world_without_the_caches_leaves_no_file() {
        let mats = materials();
        let dir = std::env::temp_dir().join(format!("cw_caches_off_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let mut tool = SalvageCacheTool::new(&mats, Some(&dir));
        tool.save();
        assert!(
            !dir.join(SAVE_FILE).exists(),
            "nothing looted, nothing to write"
        );
        let _ = std::fs::remove_dir_all(&dir);
        // Without a directory nothing is ever written.
        let mut loose = SalvageCacheTool::new(&mats, None);
        loose.looted.insert(1);
        loose.save();
        assert!(loose.save_path.is_none());
    }
}
