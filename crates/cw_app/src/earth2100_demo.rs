//! `--set earth2100_demo=1` (R14 stage 4): the game of `packs/earth_2100` in one picture. A
//! weathered ruin ahead of the camera, a hostile machine on patrol before it, a proximity sensor
//! that sets off a beacon strobe when the machine comes near, and a heatwave (`=2`: a superstorm).
//! In fly mode the machine is held at the alarm for the picture and then goes on patrol; a walking
//! player (`--survival`) is hunted at once. The ruin, the machine and the devices come from
//! nothing, like the other demos.

use crate::ballistics_demo::{build_column, stand, tagged};
use crate::camera::FlyCamera;
use crate::industry_demo::place_m;
use crate::micro_world::{DEMO_LAMP_V, MicroWorldTool, build_part, facing_yaw, support_top_m};
use crate::sim_animals::AnimalsTool;
use cw_core::consts::VOXEL_SIZE_M;
use cw_core::glam::{DVec3, IVec3};
use cw_core::ids::MaterialId;
use cw_data::MaterialRegistry;
use cw_render_smooth::wind::BendActor;
use cw_sim::{SimEvent, VoxelBox};
use cw_sim_climate::{ClimateHandle, ExtremeKind};
use cw_sim_industry::{
    BenchSupply, Blueprint, DEFAULT_DEVICE_SCALE_M, DEFAULT_SOURCE_RESISTANCE_OHM, DevicePose, Pin,
    PinRef,
};
use cw_voxel::VoxelWorld;

/// `--set` key of the demo.
pub const DEMO_KEY: &str = "earth2100_demo";
/// All `--set` keys of this module (so the render settings parser skips them).
pub const KEYS: [&str; 1] = [DEMO_KEY];

/// A stretch of wall: from and to (right of the view, ahead of the camera), m, and the tops of
/// its broken masonry on the way, voxels from the eye.
type Wall = ((f64, f64), (f64, f64), &'static [i32]);
/// The ruin: a gable with a doorway, and what is left of the walls at its sides.
const WALLS: [Wall; 4] = [
    ((-3.6, 7.4), (0.5, 7.4), &[13, 14, 12, 9, 10, 6, 3, 4, 8, 9]),
    ((1.7, 7.4), (3.8, 7.4), &[7, 8, 5, 1, 2, -4]),
    ((-3.6, 7.4), (-3.6, 4.6), &[13, 9, 7, 2, -3, -9, -12]),
    ((3.8, 7.4), (3.8, 5.6), &[-4, -7, -10, -13]),
];
/// Thickness of the walls, voxels.
const THICKNESS: i32 = 4;
/// Fallen blocks: right, ahead, m, half the edge and the top, voxels from the eye.
const BLOCKS: [(f64, f64, i32, i32); 3] =
    [(2.6, 5.9, 2, -13), (-2.4, 5.4, 3, -12), (3.0, 4.8, 1, -14)];
/// The stumps of pillars the strobe and the sensor stand on, likewise.
const STROBE_STUMP: (f64, f64, i32, i32) = (-1.0, 3.1, 2, -7);
const SENSOR_STUMP: (f64, f64, i32, i32) = (-0.1, 3.0, 2, -11);
/// Where the machine stands, m to the right and ahead.
const MACHINE_AT: (f64, f64) = (0.95, 4.2);
/// Its target from there, m towards the camera and to the left: less than any attack range, so
/// that it only turns.
const TARGET_BACK_M: f64 = 0.75;
const TARGET_LEFT_M: f64 = 0.95;
/// Seconds the machine has to turn before the picture, and until it is let go.
const SETTLE_S: f64 = 3.0;
const HOLD_S: f64 = 60.0;
/// The strobe counts as lit from here, lm.
const LIT_LM: f64 = 100.0;
/// Length of the extreme event, game days.
const EVENT_DAYS: f32 = 2.0;
/// Plants part this far around the devices, m.
const CLEARING_M: f32 = 0.45;

/// The devices of a perimeter alarm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Alarm {
    /// The proximity sensor.
    pub sensor: u32,
    /// The beacon strobe it switches.
    pub strobe: u32,
}

/// What the scene acts on besides the voxels.
pub struct Actors<'a> {
    /// The animals and machines.
    pub animals: &'a AnimalsTool,
    /// The climate, if the world has one.
    pub climate: Option<&'a ClimateHandle>,
    /// The placed devices.
    pub micro: &'a mut MicroWorldTool,
    /// The player walks (and is the machine's target).
    pub walking: bool,
}

/// The scripted scene.
pub struct Earth2100Demo {
    weather: ExtremeKind,
    /// Seconds since the ruin stands.
    age_s: Option<f64>,
    alarm: Option<Alarm>,
    held: bool,
    clearings: Vec<BendActor>,
}

impl Earth2100Demo {
    /// The demo if the `--set` overrides ask for it.
    pub fn from_overrides(overrides: &[(String, f32)]) -> Option<Self> {
        let mode = crate::sim_hydro::override_value(overrides, DEMO_KEY).filter(|v| *v >= 0.5)?;
        Some(Self {
            weather: if mode >= 1.5 {
                ExtremeKind::Superstorm
            } else {
                ExtremeKind::Heatwave
            },
            age_s: None,
            alarm: None,
            held: false,
            clearings: Vec::new(),
        })
    }

    /// The machine stands where it should, the strobe is in a flash and the weather is extreme.
    pub fn shot_ready(&self, micro: &MicroWorldTool, climate: Option<&ClimateHandle>) -> bool {
        let lit = (self.alarm)
            .and_then(|a| micro.world().device(a.strobe))
            .is_some_and(|d| d.reading().light_lm > LIT_LM);
        lit && self.age_s.is_some_and(|s| s >= SETTLE_S)
            && climate.is_none_or(|c| c.extreme().kind == self.weather)
    }

    /// The plants around the devices part.
    pub fn bend_actors(&self) -> &[BendActor] {
        &self.clearings
    }

    /// One frame with the settled world; returns what the ruin changed in it.
    pub fn frame(
        &mut self,
        world: &mut VoxelWorld,
        registry: &MaterialRegistry,
        camera: &mut FlyCamera,
        actors: Actors<'_>,
        dt_s: f64,
    ) -> Option<SimEvent> {
        if let Some(age_s) = self.age_s.as_mut() {
            *age_s += dt_s;
            if self.held && *age_s >= HOLD_S {
                self.held = false;
                actors.animals.handle.set_player(None);
            }
            return None;
        }
        if !actors.walking && stand(world, camera) {
            return None;
        }
        self.age_s = Some(0.0);
        if let Some(climate) = actors.climate {
            climate.force_event_underway(self.weather, 1.0, EVENT_DAYS);
        }
        let changed = build_ruin(world, registry, camera);
        self.post_machine(world, registry, camera, &actors);

        let on_top = |(right_m, ahead_m, ..): (f64, f64, i32, i32)| {
            on_ground(world, registry, camera, right_m, ahead_m)
        };
        let (sensor_m, strobe_m) = (on_top(SENSOR_STUMP), on_top(STROBE_STUMP));
        let yaw_rad = facing_yaw(camera.forward()) + std::f32::consts::PI;
        match place_alarm(actors.micro, registry, sensor_m, strobe_m, yaw_rad) {
            Ok(alarm) => self.alarm = Some(alarm),
            Err(e) => tracing::error!("earth_2100 demo: {e}"),
        }
        self.clearings = [sensor_m, strobe_m]
            .map(|pos_m| BendActor {
                pos_m,
                radius_m: CLEARING_M,
            })
            .to_vec();
        changed.map(|region| SimEvent::VoxelsAdded { region })
    }

    /// Puts the first hostile machine of the data before the ruin.
    fn post_machine(
        &mut self,
        world: &VoxelWorld,
        registry: &MaterialRegistry,
        camera: &FlyCamera,
        actors: &Actors<'_>,
    ) {
        let animals = actors.animals;
        let mut species = animals.registry().species().iter();
        let Some(spec) = species.find(|s| s.mechanical && s.hostile_to_player) else {
            tracing::warn!("earth_2100 demo: the data has no hostile machine");
            return;
        };
        let (right_m, ahead_m) = MACHINE_AT;
        let feet_m = on_ground(world, registry, camera, right_m, ahead_m);
        if !actors.walking {
            // Together with the machine, before it can wander off.
            let target_m = place_m(camera, right_m - TARGET_LEFT_M, ahead_m - TARGET_BACK_M);
            animals.handle.set_player(Some(target_m.with_y(feet_m.y)));
            self.held = true;
        }
        animals.handle.spawn_species(&spec.name, feet_m);
    }
}

/// Places a proximity sensor at `sensor_m` and a beacon strobe at `strobe_m`, wires them into one
/// loop and switches it on: on the tap of a running turbine near by, else on the bench battery.
pub fn place_alarm(
    micro: &mut MicroWorldTool,
    registry: &MaterialRegistry,
    sensor_m: DVec3,
    strobe_m: DVec3,
    yaw_rad: f32,
) -> Result<Alarm, String> {
    let sensor_part = build_part(Blueprint::ProximitySensor, registry);
    let strobe_part = build_part(Blueprint::BeaconStrobe, registry);
    let (sensor_part, strobe_part) = (
        sensor_part.map_err(|e| e.to_string())?,
        strobe_part.map_err(|e| e.to_string())?,
    );
    let mut place = |part, pos_m| {
        let pose = DevicePose {
            pos_m,
            yaw_rad,
            scale_m: DEFAULT_DEVICE_SCALE_M,
        };
        let supply = BenchSupply {
            emf_v: DEMO_LAMP_V,
            source_resistance_ohm: DEFAULT_SOURCE_RESISTANCE_OHM,
        };
        micro.place(part, pose, supply)
    };
    let alarm = Alarm {
        sensor: place(sensor_part, sensor_m),
        strobe: place(strobe_part, strobe_m),
    };
    let pin = |device, pin| PinRef { device, pin };
    for (from, to) in [(Pin::B, Pin::A), (Pin::A, Pin::B)] {
        micro.connect(pin(alarm.sensor, from), pin(alarm.strobe, to))?;
    }
    micro.set_power(alarm.strobe, true);
    Ok(alarm)
}

/// The ground (or masonry) `right_m` to the right and `ahead_m` ahead, at most at eye height.
fn on_ground(
    world: &VoxelWorld,
    registry: &MaterialRegistry,
    camera: &FlyCamera,
    right_m: f64,
    ahead_m: f64,
) -> DVec3 {
    let at = place_m(camera, right_m, ahead_m);
    let row = (at.y / f64::from(VOXEL_SIZE_M)).floor() as i32;
    support_top_m(world, registry, at.x, at.z, row).map_or(at, |y| at.with_y(y))
}

/// Builds the walls, the fallen blocks and the stumps from the ground up; returns their box.
fn build_ruin(
    world: &mut VoxelWorld,
    registry: &MaterialRegistry,
    camera: &FlyCamera,
) -> Option<VoxelBox> {
    let stone = tagged(registry, "stone")?;
    let mut changed: Option<VoxelBox> = None;
    let mut raise = |right_m: f64, ahead_m: f64, top: i32| {
        if let Some(built) = raise_column(world, registry, camera, stone, (right_m, ahead_m), top) {
            changed = Some(changed.map_or(built, |c| c.union(built)));
        }
    };
    // Half voxel steps leave no gap whichever way a wall runs.
    let step_m = 0.5 * f64::from(VOXEL_SIZE_M);
    for ((right0, ahead0), (right1, ahead1), tops) in WALLS {
        let along = ((right1 - right0), (ahead1 - ahead0));
        let length_m = along.0.hypot(along.1);
        let dir = (along.0 / length_m, along.1 / length_m);
        let steps = (length_m / step_m).round() as usize;
        for i in 0..steps {
            let s_m = (i as f64 + 0.5) * step_m;
            for deep in 0..2 * THICKNESS {
                let d_m = (f64::from(deep) + 0.5) * step_m;
                let right_m = right0 + dir.0 * s_m - dir.1 * d_m;
                let ahead_m = ahead0 + dir.1 * s_m + dir.0 * d_m;
                raise(right_m, ahead_m, tops[i * tops.len() / steps]);
            }
        }
    }
    for (right_m, ahead_m, half, top) in BLOCKS.into_iter().chain([STROBE_STUMP, SENSOR_STUMP]) {
        for a in -2 * half..=2 * half {
            for b in -2 * half..=2 * half {
                let (da, db) = (f64::from(a) * step_m, f64::from(b) * step_m);
                raise(right_m + da, ahead_m + db, top);
            }
        }
    }
    changed
}

/// Fills one column up to `top` voxels from the eye.
fn raise_column(
    world: &mut VoxelWorld,
    registry: &MaterialRegistry,
    camera: &FlyCamera,
    material: MaterialId,
    (right_m, ahead_m): (f64, f64),
    top: i32,
) -> Option<VoxelBox> {
    let at = place_m(camera, right_m, ahead_m).with_y(camera.position_m.y);
    let column = (at / f64::from(VOXEL_SIZE_M)).floor().as_ivec3() + IVec3::Y * top;
    build_column(world, registry, column, material)
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use cw_core::coords::VoxelPos;
    use cw_sim::Sim;
    use cw_voxel::{Voxel, VoxelBounds};
    use std::sync::Arc;

    #[test]
    fn the_machine_before_the_ruin_sets_off_the_strobe() {
        let materials = Arc::new(MaterialRegistry::load_bundled().expect("materials"));
        let p = VoxelPos::new;
        let mut world = VoxelWorld::new(VoxelBounds::new(p(-160, -32, -160), p(160, 160, 160)));
        let rock = Voxel::from_material(materials.id_of("granite").expect("granite"));
        world.fill_box(p(-160, -32, -160), p(160, 0, 160), rock);
        let port = cw_sim::ForagePort::new();
        let created = crate::sim_animals::create(&[], &materials, port).expect("data");
        let (subsystem, animals) = created.expect("switched on");
        let mut sim = Sim::new(7);
        sim.add_subsystem(Box::new(subsystem), 1);
        let mut micro = MicroWorldTool::new(Arc::clone(&materials), None, &[]);
        assert!(Earth2100Demo::from_overrides(&[]).is_none());
        let set = [(DEMO_KEY.to_owned(), 1.0)];
        let mut demo = Earth2100Demo::from_overrides(&set).expect("on");
        assert_eq!(demo.weather, ExtremeKind::Heatwave);
        let mut camera = FlyCamera::new(DVec3::new(0.0, 9.0, 0.0), 0.0, 0.0);
        let (mut built, mut shots) = (0, 0);
        let mut run = |demo: &mut Earth2100Demo, seconds: u32| {
            for _ in 0..seconds * 20 {
                let actors = Actors {
                    animals: &animals,
                    climate: None,
                    micro: &mut micro,
                    walking: false,
                };
                let changed = demo.frame(&mut world, &materials, &mut camera, actors, 0.05);
                built += u32::from(changed.is_some());
                sim.tick(&mut world, &materials);
                micro.set_nearby_targets(&animals.positions_m());
                micro.step(None, 0.05);
                shots += u32::from(demo.shot_ready(&micro, None));
            }
            (built, shots)
        };
        let (built, shots) = run(&mut demo, 10);
        assert!(built == 1 && shots > 10, "{built} ruins, {shots} pictures");
        assert!(demo.held && demo.bend_actors().len() == 2);
        run(&mut demo, 60);
        assert!(!demo.held, "let go");
        // Both devices stand on their stumps, the machine on the ground.
        let alarm = demo.alarm.expect("placed");
        let height = |id| micro.world().device(id).expect("device").pose.pos_m.y;
        assert!(height(alarm.strobe) > height(alarm.sensor) && height(alarm.sensor) > 0.2);
        let snap = animals.handle.snapshot();
        assert!(snap.animals.len() == 1 && snap.combat[0].hitbox.mechanical);
        assert_eq!(snap.animals[0].pos_m.y, 0.0);
    }
}
