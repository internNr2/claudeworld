//! Stamping building pieces into the world (R18 stage 2): where a piece snaps to, which voxels it
//! fills, what it costs, and the stamp itself.
//!
//! **Snapping.** A piece moves on the horizontal grid of its definition, in world voxels, so that
//! pieces meet edge to edge wherever they are built from. It stands on the floor it is aimed at:
//! exactly on what was built, and on a [`GROUND_SNAP_VOXELS`] grid on natural ground, so that
//! neighbours on slightly uneven ground are level. Against a built side it reaches into what is
//! there by less than a grid step rather than leave a gap.
//!
//! **Mass.** Only gas, liquid and plant voxels are filled; what is solid stays and costs nothing.
//! Every filled voxel takes one voxel mass of the material out of the inventory. The plants that
//! made way go into the inventory as if they had been picked, and liquid is pushed aside, so that
//! nothing appears or disappears.

use crate::interaction::{Aim, BodyBox, DisplaceLiquid, event_region, laid_voxel};
use crate::inventory::Inventory;
use cw_core::consts::VOXEL_SIZE_M;
use cw_core::coords::VoxelPos;
use cw_core::glam::IVec3;
use cw_core::ids::MaterialId;
use cw_data::{BuildingPieceDef, MaterialRegistry, MicroShape, Phase, piece_voxels};
use cw_sim::SimEvent;
use cw_voxel::{RayHit, UnloadedPolicy, Voxel, VoxelWorld, raycast_with};
use std::collections::BTreeMap;

/// Vertical grid of pieces on natural ground, voxels.
pub const GROUND_SNAP_VOXELS: i32 = 2;

/// Where a piece lies: the minimum corner of its slot and its quarter turns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PiecePose {
    /// World voxel of the minimum corner of the slot.
    pub anchor: VoxelPos,
    /// Quarter turns, see [`cw_data::piece_voxels`].
    pub rot_quarter_turns: u8,
}

/// Why a piece cannot be stamped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StampBlock {
    /// No material is selected.
    NoSelection,
    /// The material is not a solid one builds with (loose ground, a liquid, a plant).
    NotSolid,
    /// Part of the piece is outside the world or not loaded.
    NotLoaded,
    /// The player stands in it.
    InsideBody,
    /// Everything it would fill is solid already.
    Occupied,
    /// The liquid it would fill finds no other room.
    NoRoomForLiquid,
    /// The inventory holds too little of the material.
    NotEnough {
        /// Held in milligrams.
        have_mg: u64,
        /// The piece in milligrams.
        need_mg: u64,
    },
}

/// What stamping needs besides the world.
#[derive(Clone, Copy)]
pub struct StampEnv<'a> {
    /// The materials.
    pub registry: &'a MaterialRegistry,
    /// How liquid is displaced; without it a piece cannot be stamped into liquid.
    pub displace: Option<DisplaceLiquid<'a>>,
    /// The player's body, into which nothing is stamped (`None`: a free camera).
    pub body: Option<BodyBox>,
}

/// What a stamp would do.
#[derive(Clone, Debug, PartialEq)]
pub struct StampPlan {
    /// Voxels the piece fills, sorted by y, z and x.
    pub fill: Vec<VoxelPos>,
    /// Mass of the material they take, mg.
    pub need_mg: u64,
    /// Masses of the plants that make way, mg.
    pub cleared: Vec<(MaterialId, u64)>,
    /// Displaced liquid, to be written before the piece.
    displaced: Vec<(VoxelPos, Voxel)>,
}

/// Whether a voxel of the material is only the drawn shape of a plant (grass, leaves, flowers).
fn is_plant(registry: &MaterialRegistry, v: Voxel) -> bool {
    (registry.get(v.material())).is_some_and(|m| m.detail.micro_shape != MicroShape::None)
}

/// Whether the voxel carries a piece: solid or loose ground, but no plant.
fn carries(registry: &MaterialRegistry, v: Voxel) -> bool {
    !is_plant(registry, v)
        && (registry.get(v.material()))
            .is_some_and(|m| matches!(m.phase, Phase::Solid | Phase::Granular))
}

/// Picks what a piece can be aimed at within `reach_m`: the first voxel that carries it, through
/// plants and water.
pub fn pick_support(
    world: &VoxelWorld,
    registry: &MaterialRegistry,
    aim: &Aim,
    reach_m: f32,
    unloaded: UnloadedPolicy,
) -> Option<RayHit> {
    let eye_m = aim.eye_m.as_vec3();
    let carries = |v| carries(registry, v);
    raycast_with(world, eye_m, aim.forward, reach_m, carries, unloaded)
}

/// The pose of `def` with these turns at the `hit` of `aim`; `None` if the eye is in solid matter.
pub fn snap_piece(
    world: &VoxelWorld,
    registry: &MaterialRegistry,
    def: &BuildingPieceDef,
    rot_quarter_turns: u8,
    aim: &Aim,
    hit: &RayHit,
) -> Option<PiecePose> {
    if hit.normal == IVec3::ZERO {
        return None;
    }
    let voxels = piece_voxels(def, rot_quarter_turns);
    let first = IVec3::from_array(*voxels.first()?);
    let (lo, hi) = (voxels.iter().map(|&v| IVec3::from_array(v)))
        .fold((first, first), |(lo, hi), v| (lo.min(v), hi.max(v)));
    let hi = hi + IVec3::ONE;
    let point =
        (aim.eye_m + aim.forward.as_dvec3() * f64::from(hit.distance_m)) / f64::from(VOXEL_SIZE_M);
    let (snap, before) = (i32::from(def.snap_voxels.max(1)), hit.previous.0);
    let mut anchor = IVec3::ZERO;
    for a in [0, 2] {
        anchor[a] = match hit.normal[a] {
            0 => {
                let middle = 0.5 * f64::from(lo[a] + hi[a]);
                ((point[a] - middle) / f64::from(snap)).round() as i32 * snap
            }
            // Flush with the side or a little into it, but always over the voxel before it.
            1 => {
                let at = (before[a] - lo[a]).div_euclid(snap) * snap;
                if at + hi[a] > before[a] {
                    at
                } else {
                    at + snap
                }
            }
            _ => {
                let at = -(hi[a] - before[a] - 1).div_euclid(snap) * snap;
                if at + lo[a] <= before[a] {
                    at
                } else {
                    at - snap
                }
            }
        };
    }
    anchor.y = base_row(world, registry, def, hit);
    Some(PiecePose {
        anchor: VoxelPos(anchor),
        rot_quarter_turns,
    })
}

/// The voxel row the piece stands on.
fn base_row(
    world: &VoxelWorld,
    registry: &MaterialRegistry,
    def: &BuildingPieceDef,
    hit: &RayHit,
) -> i32 {
    let height = i32::from(def.size_voxels.1);
    let (at, before) = (hit.voxel.0, hit.previous.0);
    // On top of a voxel: exactly if it was built, else on the ground grid.
    let on = |floor: IVec3| {
        let top = floor.y + 1;
        if world.get(VoxelPos(floor)).is_placed() {
            top
        } else {
            top.div_euclid(GROUND_SNAP_VOXELS) * GROUND_SNAP_VOXELS
        }
    };
    match hit.normal.y {
        1 => return on(at),
        -1 => return before.y + 1 - height,
        _ => {}
    }
    let floor = (1..=height)
        .map(|down| before - IVec3::Y * down)
        .find(|&p| carries(registry, world.get(VoxelPos(p))))
        .map(on);
    let built = (0..height)
        .take_while(|&down| world.get(VoxelPos(at - IVec3::Y * down)).is_placed())
        .last()
        .map(|down| at.y - down);
    // A slab continues the slab it is aimed at, a wall stands on the floor before it.
    let flat = height <= i32::from(def.snap_voxels);
    let (first, second) = if flat { (built, floor) } else { (floor, built) };
    first.or(second).unwrap_or(before.y)
}

/// What stamping `def` of `material` at `pose` would do, whether or not it can be paid.
pub fn plan_stamp(
    world: &VoxelWorld,
    env: &StampEnv<'_>,
    def: &BuildingPieceDef,
    pose: PiecePose,
    material: Option<MaterialId>,
) -> Result<StampPlan, StampBlock> {
    let registry = env.registry;
    let material = material.ok_or(StampBlock::NoSelection)?;
    let builds =
        |m: &cw_data::Material| m.phase == Phase::Solid && m.detail.micro_shape == MicroShape::None;
    if !registry.get(material).is_some_and(builds) {
        return Err(StampBlock::NotSolid);
    }
    let mut fill = Vec::new();
    let mut cleared: BTreeMap<MaterialId, u64> = BTreeMap::new();
    let mut wet = Vec::new();
    let mut inside_body = false;
    for offset in piece_voxels(def, pose.rot_quarter_turns) {
        let pos = VoxelPos(pose.anchor.0 + IVec3::from_array(offset));
        let loaded = !world.edits_need_loaded() || world.is_loaded(pos.chunk());
        if !(world.bounds().contains(pos) && loaded) {
            return Err(StampBlock::NotLoaded);
        }
        let old = world.get(pos);
        match registry.get(old.material()).map(|m| m.phase) {
            Some(Phase::Gas) => {}
            Some(Phase::Liquid) => wet.push(pos),
            _ if is_plant(registry, old) => {
                *cleared.entry(old.material()).or_insert(0) +=
                    registry.voxel_mass_mg(old.material());
            }
            _ => continue,
        }
        inside_body |= env.body.is_some_and(|b| b.overlaps_voxel(pos));
        fill.push(pos);
    }
    if inside_body {
        return Err(StampBlock::InsideBody);
    }
    if fill.is_empty() {
        return Err(StampBlock::Occupied);
    }
    // The whole piece is given, so that no liquid is moved to where the piece will be.
    let displaced = if wet.is_empty() {
        Vec::new()
    } else {
        (env.displace)
            .and_then(|displace| displace(world, &fill))
            .ok_or(StampBlock::NoRoomForLiquid)?
    };
    Ok(StampPlan {
        need_mg: fill.len() as u64 * registry.voxel_mass_mg(material),
        fill,
        cleared: cleared.into_iter().collect(),
        displaced,
    })
}

/// Whether `inventory` can pay for `plan` of `material`.
pub fn can_pay(
    plan: &StampPlan,
    material: MaterialId,
    inventory: &Inventory,
) -> Result<(), StampBlock> {
    let (have_mg, need_mg) = (inventory.material_mg(material), plan.need_mg);
    if have_mg < need_mg {
        return Err(StampBlock::NotEnough { have_mg, need_mg });
    }
    Ok(())
}

/// Stamps `def` of `material` at `pose`: takes its mass from `payer` (`None`: it is free), then
/// fills its voxels with the mark of the placed. Returns what was done and the event that wakes
/// the simulations; on an error nothing changes.
pub fn stamp_piece(
    world: &mut VoxelWorld,
    env: &StampEnv<'_>,
    def: &BuildingPieceDef,
    pose: PiecePose,
    material: Option<MaterialId>,
    payer: Option<&mut Inventory>,
) -> Result<(StampPlan, SimEvent), StampBlock> {
    let plan = plan_stamp(world, env, def, pose, material)?;
    let material = material.ok_or(StampBlock::NoSelection)?;
    let changed = (plan.fill.iter().copied()).chain(plan.displaced.iter().map(|&(p, _)| p));
    let region = event_region(changed).ok_or(StampBlock::Occupied)?;
    if let Some(inventory) = payer {
        can_pay(&plan, material, inventory)?;
        let need = [(material, plan.need_mg)];
        inventory
            .exchange(&need, &plan.cleared)
            .map_err(|_| StampBlock::NotEnough {
                have_mg: inventory.material_mg(material),
                need_mg: plan.need_mg,
            })?;
    }
    for &(pos, v) in &plan.displaced {
        world.set(pos, v);
    }
    let voxel = laid_voxel(env.registry, material);
    for &pos in &plan.fill {
        world.set(pos, voxel);
    }
    Ok((plan, SimEvent::VoxelsAdded { region }))
}
