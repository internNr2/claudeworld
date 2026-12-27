//! `--set mech_demo=1` (R12 integration): a broken wall ahead of the camera and the first hostile
//! machine of the data before it, for pictures of its armour and its visor. In fly mode the machine
//! is given a target of its own beside it, so that it stands still at an angle to the camera; a
//! walking player (`--survival`) is its target instead. `=2` keeps it stunned. A camera that hovers
//! is brought down to the ground first. The wall comes from nothing, like the other demos.

use crate::ballistics_demo::{build_column, stand, tagged};
use crate::camera::FlyCamera;
use crate::industry_demo::place_m;
use crate::micro_world::support_top_m;
use crate::sim_animals::AnimalsTool;
use cw_core::consts::VOXEL_SIZE_M;
use cw_core::glam::{DVec3, IVec3};
use cw_data::MaterialRegistry;
use cw_sim::{SimEvent, VoxelBox};
use cw_voxel::VoxelWorld;

/// `--set` key of the demo.
pub const DEMO_KEY: &str = "mech_demo";
/// All `--set` keys of this module (so the render settings parser skips them).
pub const KEYS: [&str; 1] = [DEMO_KEY];
/// Where the machine stands, m ahead of the camera and to its right.
const AHEAD_M: f64 = 2.6;
const RIGHT_M: f64 = 0.35;
/// Its target from there, m towards the camera and to the left: less than any attack range, so
/// that it only turns.
const TARGET_BACK_M: f64 = 0.75;
const TARGET_LEFT_M: f64 = 0.95;
/// The wall stands this far ahead, m; half its width and its thickness in voxels.
const WALL_AHEAD_M: f64 = 5.5;
const HALF_WIDTH: i32 = 30;
const THICKNESS: i32 = 3;
/// Tops of the broken wall from the left to the right, voxels from the eye.
const TOPS: [i32; 12] = [-9, -6, 2, 4, 3, -1, -4, -12, -10, -2, 5, 1];
/// Seconds the machine has to turn before the picture.
const SETTLE_S: f64 = 3.0;

/// The scripted scene.
pub struct MechDemo {
    stunned: bool,
    /// Seconds since the wall stands.
    age_s: Option<f64>,
}

impl MechDemo {
    /// The demo if the `--set` overrides ask for it.
    pub fn from_overrides(overrides: &[(String, f32)]) -> Option<Self> {
        let mode = crate::sim_hydro::override_value(overrides, DEMO_KEY).filter(|v| *v >= 0.5)?;
        Some(Self {
            stunned: mode >= 1.5,
            age_s: None,
        })
    }

    /// The machine stands and looks where it should.
    pub fn shot_ready(&self) -> bool {
        self.age_s.is_some_and(|s| s >= SETTLE_S)
    }

    /// One frame with the settled world; returns what the wall changed in it.
    pub fn frame(
        &mut self,
        world: &mut VoxelWorld,
        registry: &MaterialRegistry,
        camera: &mut FlyCamera,
        animals: &AnimalsTool,
        walking: bool,
        dt_s: f64,
    ) -> Option<SimEvent> {
        let Some(age_s) = self.age_s.as_mut() else {
            if !walking && stand(world, camera) {
                return None;
            }
            self.age_s = Some(0.0);
            let mut feet_m = place_m(camera, RIGHT_M, AHEAD_M);
            let row = (feet_m.y / f64::from(VOXEL_SIZE_M)).floor() as i32;
            if let Some(y) = support_top_m(world, registry, feet_m.x, feet_m.z, row) {
                feet_m.y = y;
            }
            if !walking {
                // Together with the machine, before it can wander off.
                let (ahead_m, right_m) = (AHEAD_M - TARGET_BACK_M, RIGHT_M - TARGET_LEFT_M);
                let target_m = place_m(camera, right_m, ahead_m).with_y(feet_m.y);
                animals.handle.set_player(Some(target_m));
            }
            let mut species = animals.registry().species().iter();
            match species.find(|s| s.mechanical && s.hostile_to_player) {
                Some(spec) => {
                    animals.handle.spawn_species(&spec.name, feet_m);
                }
                None => tracing::warn!("mech demo: the data has no hostile machine"),
            }
            return build_wall(world, registry, camera);
        };
        *age_s += dt_s;
        let snap = animals.handle.snapshot();
        let machines = snap.combat.iter().filter(|c| c.hitbox.mechanical);
        let near = machines.min_by(|a, b| {
            let d = |c: &cw_sim_animals::CombatView| {
                c.hitbox.center_m.distance_squared(camera.position_m)
            };
            d(a).total_cmp(&d(b))
        });
        if let Some(machine) = near
            && self.stunned
            && *age_s > 0.5 * SETTLE_S
            && machine.stun_remaining_s < 1.0
        {
            animals.handle.apply_damage(machine.hitbox.id, 0.0, true);
        }
        None
    }
}

/// The remains of a stone wall from the ground up.
fn build_wall(
    world: &mut VoxelWorld,
    registry: &MaterialRegistry,
    camera: &FlyCamera,
) -> Option<SimEvent> {
    let stone = tagged(registry, "stone")?;
    let voxel_m = f64::from(VOXEL_SIZE_M);
    let mut changed: Option<VoxelBox> = None;
    // Half voxel steps leave no gap whichever way the wall runs.
    for side in 0..4 * HALF_WIDTH {
        let top = TOPS[side as usize * TOPS.len() / (4 * HALF_WIDTH) as usize];
        for deep in 0..2 * THICKNESS {
            let right_m = (f64::from(side - 2 * HALF_WIDTH) + 0.5) * 0.5 * voxel_m;
            let ahead_m = WALL_AHEAD_M + (f64::from(deep) + 0.5) * 0.5 * voxel_m;
            let at = place_m(camera, right_m, ahead_m).with_y(camera.position_m.y);
            let column: DVec3 = (at / voxel_m).floor();
            let column = column.as_ivec3() + IVec3::Y * top;
            if let Some(built) = build_column(world, registry, column, stone) {
                changed = Some(changed.map_or(built, |c| c.union(built)));
            }
        }
    }
    changed.map(|region| SimEvent::VoxelsAdded { region })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_core::coords::VoxelPos;
    use cw_sim::Sim;
    use cw_voxel::{Voxel, VoxelBounds};

    #[test]
    fn a_machine_stands_before_the_wall_and_looks_past_the_camera() {
        let materials = MaterialRegistry::load_bundled().expect("materials");
        let p = VoxelPos::new;
        let mut world = VoxelWorld::new(VoxelBounds::new(p(-160, -32, -160), p(160, 160, 160)));
        let rock = Voxel::from_material(materials.id_of("granite").expect("granite"));
        world.fill_box(p(-160, -32, -160), p(160, 0, 160), rock);
        let port = cw_sim::ForagePort::new();
        let created = crate::sim_animals::create(&[], &materials, port).expect("data");
        let (subsystem, animals) = created.expect("switched on");
        let mut sim = Sim::new(7);
        sim.add_subsystem(Box::new(subsystem), 1);
        assert!(MechDemo::from_overrides(&[]).is_none());
        let mut demo = MechDemo::from_overrides(&[(DEMO_KEY.to_owned(), 1.0)]).expect("on");
        let mut camera = FlyCamera::new(DVec3::new(0.0, 9.0, 0.0), 0.0, 0.0);
        let mut built = 0;
        for _ in 0..100 {
            let changed = demo.frame(&mut world, &materials, &mut camera, &animals, false, 0.05);
            built += u32::from(changed.is_some());
            sim.tick(&mut world, &materials);
        }
        assert_eq!(built, 1);
        assert!(demo.shot_ready() && camera.position_m.y < 2.0);
        let snap = animals.handle.snapshot();
        assert!(snap.animals.len() == 1 && snap.combat[0].hitbox.mechanical);
        let machine = snap.animals[0];
        let to_camera = (camera.position_m - machine.pos_m).with_y(0.0);
        assert!((1.5..4.0).contains(&to_camera.length()), "{to_camera}");
        let yaw = f64::from(machine.yaw_rad);
        let faces = DVec3::new(yaw.sin(), 0.0, yaw.cos()).dot(to_camera.normalize());
        assert!((0.4..0.99).contains(&faces), "from an angle: {faces}");
    }
}
