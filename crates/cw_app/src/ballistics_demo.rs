//! `--set ballistics_demo=1` (R12 stage 1): a wall of stone and wood ahead of the camera that is
//! shot at from both sides of it. First the shots that leave craters; when the world has settled
//! again, volleys that break nothing, so that a picture finds the craters, sparks and tracers
//! together. A camera that hovers is brought down to the ground first, as the wall has to stand on
//! it. The wall comes from nothing, like the other demos.

use crate::ballistics::{BallisticsTool, SCRIPTED_SHOOTER, ScriptedShot};
use crate::camera::FlyCamera;
use crate::industry_demo::place_m;
use cw_core::consts::VOXEL_SIZE_M;
use cw_core::coords::VoxelPos;
use cw_core::glam::{DVec3, IVec3};
use cw_core::ids::MaterialId;
use cw_data::{MaterialRegistry, ProjectileDef, ProjectileKind};
use cw_sim::{SimEvent, VoxelBox};
use cw_voxel::VoxelWorld;

/// `--set` key of the demo.
pub const DEMO_KEY: &str = "ballistics_demo";
/// All `--set` keys of this module (so the render settings parser skips them).
pub const KEYS: [&str; 1] = [DEMO_KEY];
/// The wall stands this far ahead of the camera, m.
const AHEAD_M: f64 = 6.0;
/// The wall in voxels: half its width, how far it rises over the eye and how deep its foot is
/// looked for, and its thickness.
const HALF_WIDTH: i32 = 26;
const OVER_EYE: i32 = 7;
const FOOT: i32 = 60;
const THICKNESS: i32 = 3;
/// Height of the eye over the ground, m, and how far under the camera the ground is looked for.
const EYE_M: f64 = 1.7;
const HOVER: i32 = 600;
/// Frames between two shots at the wall, frames it then settles, and frames between two volleys.
const SHOT_EVERY: u32 = 14;
const SETTLE: u32 = 150;
const VOLLEY_EVERY: u32 = 100;
/// The guns stand this far to the side of the camera and under it, m.
const GUN_SIDE_M: f64 = 1.5;
const GUN_UNDER_M: f64 = 0.35;
/// What the picture shows: a tracer that has flown so far, m, and so many sparks.
const SHOWN_FLIGHT_M: std::ops::Range<f64> = 2.0..4.8;
const SHOWN_SPARKS: usize = 25;
/// Frames the sparks have to spread first.
const SPREAD: u32 = 7;

/// What to shoot with, chosen by what the projectile does.
#[derive(Clone, Copy)]
enum Gun {
    Breaker,
    Pulse,
    Slung,
}

/// The shots that leave craters: at a point of the wall, m to the right and up from the eye.
const CRATERS: [(Gun, f64, f64); 7] = [
    (Gun::Breaker, -1.3, -0.1),
    (Gun::Breaker, -1.45, -0.3),
    (Gun::Breaker, -0.6, -0.65),
    (Gun::Breaker, 1.2, 0.0),
    (Gun::Slung, 0.7, -0.6),
    (Gun::Pulse, 1.8, -0.5),
    (Gun::Pulse, 0.6, 0.2),
];
/// A volley: frame, gun and target. The stone is too hard for these.
const VOLLEY: [(u32, Gun, f64, f64); 5] = [
    (0, Gun::Pulse, -0.95, 0.2),
    (0, Gun::Slung, -0.3, -0.2),
    (3, Gun::Pulse, -1.9, 0.25),
    (12, Gun::Pulse, -0.35, 0.35),
    (15, Gun::Pulse, -1.8, -0.1),
];

/// The scripted wall.
pub struct BallisticsDemo {
    /// Frames since the wall stands.
    frame: Option<u32>,
    /// Frames in a row with enough sparks.
    sparking: u32,
}

impl BallisticsDemo {
    /// The demo if the `--set` overrides ask for it.
    pub fn from_overrides(overrides: &[(String, f32)]) -> Option<Self> {
        crate::sim_hydro::override_value(overrides, DEMO_KEY)
            .filter(|v| *v >= 0.5)
            .map(|_| Self {
                frame: None,
                sparking: 0,
            })
    }

    fn volleys_from() -> u32 {
        CRATERS.len() as u32 * SHOT_EVERY + SETTLE
    }

    /// The craters are there, a tracer is in the air and sparks fly.
    pub fn shot_ready(&self, tool: &BallisticsTool) -> bool {
        self.frame.is_some_and(|f| f > Self::volleys_from())
            && tool
                .tracers()
                .iter()
                .any(|t| SHOWN_FLIGHT_M.contains(&t.flown_m))
            && self.sparking >= SPREAD
    }

    /// One frame with the settled world; returns what the wall changed in it.
    pub fn frame(
        &mut self,
        world: &mut VoxelWorld,
        registry: &MaterialRegistry,
        camera: &mut FlyCamera,
        tool: &BallisticsTool,
    ) -> Option<SimEvent> {
        let Some(frame) = self.frame.as_mut() else {
            if stand(world, camera) {
                return None;
            }
            self.frame = Some(0);
            return build_wall(world, registry, camera);
        };
        let enough = tool.spark_count() >= SHOWN_SPARKS;
        self.sparking = if enough { self.sparking + 1 } else { 0 };
        let now = *frame;
        *frame += 1;
        let shoot = |(gun, right_m, up_m): (Gun, f64, f64), shooter: usize| {
            tool.shoot(shot(tool, camera, gun, (right_m, up_m), shooter)?);
            Some(())
        };
        let nth = (now / SHOT_EVERY) as usize;
        if let Some(&crater) = CRATERS.get(nth) {
            if now.is_multiple_of(SHOT_EVERY) {
                shoot(crater, nth);
            }
        } else if let Some(since) = now.checked_sub(Self::volleys_from()) {
            for (k, &(at, gun, right_m, up_m)) in VOLLEY.iter().enumerate() {
                if since % VOLLEY_EVERY == at {
                    shoot((gun, right_m, up_m), k);
                }
            }
        }
        None
    }
}

/// A shot of `gun` from beside the camera at a point of the wall.
fn shot(
    tool: &BallisticsTool,
    camera: &FlyCamera,
    gun: Gun,
    (right_m, up_m): (f64, f64),
    shooter: usize,
) -> Option<ScriptedShot> {
    let defs = tool.registry();
    let wanted = |d: &ProjectileDef| match gun {
        Gun::Breaker => d.kind == ProjectileKind::Kinetic && d.ammo_tag.is_none(),
        Gun::Slung => d.ammo_tag.is_some(),
        Gun::Pulse => d.kind == ProjectileKind::Emp,
    };
    // From the far side, so that one sees the tracers from the side.
    let side_m = -GUN_SIDE_M * right_m.signum();
    let muzzle_m = place_m(camera, side_m, 0.6) - DVec3::Y * GUN_UNDER_M;
    let target_m = place_m(camera, right_m, AHEAD_M) + DVec3::Y * up_m;
    Some(ScriptedShot {
        def_idx: defs.iter().position(wanted)?,
        shooter: SCRIPTED_SHOOTER - shooter as u64,
        muzzle_m,
        dir: target_m - muzzle_m,
    })
}

/// The first material with `tag`.
pub(crate) fn tagged(registry: &MaterialRegistry, tag: &str) -> Option<MaterialId> {
    let has = |m: &cw_data::Material| m.tags.iter().any(|t| t == tag);
    registry.iter().find(|(_, m)| has(m)).map(|(id, _)| id)
}

/// Brings a camera that hovers down to eye height over the ground. Returns whether it moved.
pub(crate) fn stand(world: &VoxelWorld, camera: &mut FlyCamera) -> bool {
    let voxel_m = f64::from(VOXEL_SIZE_M);
    let eye = (camera.position_m / voxel_m).floor().as_ivec3();
    let air = (0..HOVER).take_while(|&down| world.get(VoxelPos(eye - IVec3::Y * down)).is_air());
    let over_ground_m = air.count() as f64 * voxel_m;
    if over_ground_m <= EYE_M + 1.0 {
        return false;
    }
    camera.position_m.y -= over_ground_m - EYE_M;
    camera.pitch = 0.0;
    true
}

/// The wall, stone on the left and wood on the right, from the ground to over the eye.
fn build_wall(
    world: &mut VoxelWorld,
    registry: &MaterialRegistry,
    camera: &FlyCamera,
) -> Option<SimEvent> {
    let (stone, wood) = (tagged(registry, "stone")?, tagged(registry, "wood")?);
    let voxel_m = f64::from(VOXEL_SIZE_M);
    let mut changed: Option<VoxelBox> = None;
    let top = (camera.position_m.y / voxel_m).floor() as i32 + OVER_EYE;
    // Half voxel steps leave no gap whichever way the wall runs.
    for side in -2 * HALF_WIDTH..2 * HALF_WIDTH {
        let material = if side < 0 { stone } else { wood };
        for deep in 0..2 * THICKNESS {
            let right_m = (f64::from(side) + 0.5) * 0.5 * voxel_m;
            let ahead_m = AHEAD_M + (f64::from(deep) + 0.5) * 0.5 * voxel_m;
            let at = place_m(camera, right_m, ahead_m);
            let column = IVec3::new(
                (at.x / voxel_m).floor() as i32,
                top,
                (at.z / voxel_m).floor() as i32,
            );
            let Some(built) = build_column(world, registry, column, material) else {
                continue;
            };
            changed = Some(changed.map_or(built, |c| c.union(built)));
        }
    }
    tracing::info!(?changed, "ballistics demo: the wall stands");
    changed.map(|region| SimEvent::VoxelsAdded { region })
}

/// Fills the air under `top` down to the ground.
pub(crate) fn build_column(
    world: &mut VoxelWorld,
    registry: &MaterialRegistry,
    top: IVec3,
    material: MaterialId,
) -> Option<VoxelBox> {
    let voxel = cw_game::laid_voxel(registry, material);
    let at = |down: i32| VoxelPos(top - IVec3::Y * down);
    let height = (0..FOOT).take_while(|&down| world.get(at(down)).is_air());
    let height = height.count() as i32;
    for down in 0..height {
        world.set(at(down), voxel);
    }
    (height > 0).then(|| VoxelBox::single(at(0)).union(VoxelBox::single(at(height - 1))))
}
