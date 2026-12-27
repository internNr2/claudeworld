//! Projectiles in flight and what they do to the world (R12 stage 1): gravity and quadratic
//! drag in fixed steps, a swept test against voxels and hitboxes that nothing slips through, and
//! craters whose size depends on how hard the material is.
//!
//! [`ProjectileWorld`] knows no weapon and no creature: what flies comes from the
//! [`ProjectileRegistry`], what can be hit besides voxels is handed in as [`TargetHitbox`]es, and
//! what happened comes back as [`ImpactEvent`]s. The result depends only on the seed and the
//! order of the calls.

use crate::EVENT_MARGIN_VOXELS;
use cw_core::consts::VOXEL_SIZE_M;
use cw_core::coords::VoxelPos;
use cw_core::glam::{DVec3, IVec3, Vec3};
use cw_core::ids::MaterialId;
use cw_core::rng::derive_seed;
use cw_data::{MaterialRegistry, Phase, ProjectileDef, ProjectileKind, ProjectileRegistry};
use cw_physics::GRAVITY_M_S2;
use cw_sim::VoxelBox;
use cw_voxel::{UnloadedPolicy, Voxel, VoxelWorld, raycast_with};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Steps of the flight per simulation tick.
pub const BALLISTICS_STEPS_PER_TICK: u32 = 6;
/// Length of a step, s.
pub const BALLISTICS_DT_S: f64 = cw_core::time::TICK_DT_S / BALLISTICS_STEPS_PER_TICK as f64;
/// A projectile that hit nothing for this long is gone, s.
const MAX_AGE_S: f64 = 10.0;
/// Most projectiles in the air; the oldest go first.
const MAX_ACTIVE: usize = 512;
/// Share of the crater radius inside which everything soft enough breaks; the rim beyond it is
/// ragged.
const CRATER_CORE: f32 = 0.6;
/// How much of the rim is lost in a material as hard as the projectile can just break.
const RIM_HARDNESS_LOSS: f32 = 0.5;
/// The crater is centred this far under the surface (along the flight), voxels.
const CRATER_DEPTH_VOXELS: f64 = 0.25;

/// Who shot, or who is hit. The caller gives the numbers their meaning.
pub type ActorId = u64;

/// Something besides voxels that can be hit: an upright capsule.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TargetHitbox {
    /// Who it is; a shooter does not hit itself.
    pub id: ActorId,
    /// Its middle, world metres.
    pub center_m: DVec3,
    /// Radius, m.
    pub radius_m: f64,
    /// Half of the whole height, m (up to the radius: a sphere).
    pub half_height_m: f64,
}

/// A projectile in flight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Projectile {
    /// Identity, counted up from 0.
    pub id: u64,
    /// Index into the [`ProjectileRegistry`].
    pub def_idx: usize,
    /// Who shot it.
    pub owner: ActorId,
    /// Position, world metres.
    pub pos_m: DVec3,
    /// Position before the last step, world metres.
    pub prev_pos_m: DVec3,
    /// Velocity, m/s.
    pub vel_m_s: DVec3,
    /// Time since the launch, s.
    pub age_s: f64,
    /// Length of the way flown, m.
    pub flown_m: f64,
}

/// The way a projectile went in the last step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlightSegment {
    /// Which projectile.
    pub projectile: u64,
    /// Index into the [`ProjectileRegistry`].
    pub def_idx: usize,
    /// Length of the way flown before this step, m.
    pub flown_m: f64,
    /// Where the step began, world metres.
    pub from_m: DVec3,
    /// Where it ended, or where the projectile hit something, world metres.
    pub to_m: DVec3,
    /// Share of the step it took to get there (1 unless it hit something).
    pub share: f32,
}

/// A voxel broken out of the world.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CarvedVoxel {
    /// Where it was.
    pub pos: VoxelPos,
    /// What it was.
    pub voxel: Voxel,
}

/// What was hit.
#[derive(Clone, Debug, PartialEq)]
pub enum ImpactKind {
    /// The world.
    Voxel {
        /// The material of the voxel that was hit.
        material: MaterialId,
        /// The voxels broken out; they are air now. Empty if the material is too hard.
        carved_voxels: Vec<CarvedVoxel>,
    },
    /// A [`TargetHitbox`].
    Entity {
        /// Who.
        id: ActorId,
        /// Hit points it loses.
        damage: f32,
        /// The harm is an electromagnetic pulse, which only machines mind.
        is_emp: bool,
        /// Momentum handed over, N s.
        impulse_n_s: DVec3,
    },
}

/// A projectile hit something (and is gone).
#[derive(Clone, Debug, PartialEq)]
pub struct ImpactEvent {
    /// Which projectile.
    pub projectile: u64,
    /// Index into the [`ProjectileRegistry`].
    pub def_idx: usize,
    /// Who shot it.
    pub owner: ActorId,
    /// Where, world metres.
    pub position_m: DVec3,
    /// Unit normal of the surface that was hit.
    pub normal: Vec3,
    /// Velocity at the impact, m/s.
    pub velocity_m_s: DVec3,
    /// Share of the step at which it hit.
    pub share: f32,
    /// Colour of the sparks and the flash.
    pub tracer_color_srgb: (u8, u8, u8),
    /// What was hit.
    pub kind: ImpactKind,
}

impl ImpactEvent {
    /// The region of the crater with the margin that events about voxels carry; `None` if
    /// nothing broke. The subsystems must hear of it as `SimEvent::VoxelsRemoved`.
    pub fn carved_region(&self) -> Option<VoxelBox> {
        let ImpactKind::Voxel { carved_voxels, .. } = &self.kind else {
            return None;
        };
        let bounds =
            (carved_voxels.iter().map(|c| VoxelBox::single(c.pos))).reduce(VoxelBox::union)?;
        let margin = IVec3::splat(EVENT_MARGIN_VOXELS);
        Some(VoxelBox::new(
            VoxelPos(bounds.min.0 - margin),
            VoxelPos(bounds.max.0 + margin),
        ))
    }
}

/// Every projectile in flight.
#[derive(Clone, Debug)]
pub struct ProjectileWorld {
    defs: Arc<ProjectileRegistry>,
    seed: u64,
    next_id: u64,
    steps: u64,
    /// In the order they were shot.
    active: Vec<Projectile>,
    segments: Vec<FlightSegment>,
    /// The step from which each shooter may shoot again.
    ready_at_step: BTreeMap<ActorId, u64>,
}

impl ProjectileWorld {
    /// An empty sky; `seed` shapes the craters.
    pub fn new(defs: Arc<ProjectileRegistry>, seed: u64) -> Self {
        Self {
            defs,
            seed,
            next_id: 0,
            steps: 0,
            active: Vec::new(),
            segments: Vec::new(),
            ready_at_step: BTreeMap::new(),
        }
    }

    /// The projectiles that can be shot.
    pub fn registry(&self) -> &Arc<ProjectileRegistry> {
        &self.defs
    }

    /// The projectiles in flight, in the order they were shot.
    pub fn active(&self) -> &[Projectile] {
        &self.active
    }

    /// The ways flown in the last step, those that ended in a hit too.
    pub fn segments(&self) -> &[FlightSegment] {
        &self.segments
    }

    /// Whether `owner` has waited long enough since its last shot.
    pub fn is_ready(&self, owner: ActorId) -> bool {
        self.ready_at_step
            .get(&owner)
            .is_none_or(|at| self.steps >= *at)
    }

    /// `owner` shoots projectile `def_idx` from `muzzle_m` along `dir`. Returns the id of the
    /// projectile, or `None` while the shooter is not ready, for an unknown projectile or for a
    /// direction that is none.
    pub fn fire(
        &mut self,
        def_idx: usize,
        owner: ActorId,
        muzzle_m: DVec3,
        dir: DVec3,
    ) -> Option<u64> {
        let def = self.defs.get(def_idx)?;
        let dir = dir.try_normalize()?;
        if !muzzle_m.is_finite() || !self.is_ready(owner) {
            return None;
        }
        let wait = (f64::from(def.cooldown_s) / BALLISTICS_DT_S).round() as u64;
        // Only shooters that still wait are remembered.
        let now = self.steps;
        self.ready_at_step.retain(|_, at| *at > now);
        self.ready_at_step.insert(owner, now + wait);
        if self.active.len() >= MAX_ACTIVE {
            self.active.remove(0);
        }
        let id = self.next_id;
        self.next_id += 1;
        self.active.push(Projectile {
            id,
            def_idx,
            owner,
            pos_m: muzzle_m,
            prev_pos_m: muzzle_m,
            vel_m_s: dir * f64::from(def.muzzle_speed_m_s),
            age_s: 0.0,
            flown_m: 0.0,
        });
        Some(id)
    }

    /// Flies every projectile [`BALLISTICS_DT_S`] further, in the order they were shot. What hits
    /// a voxel breaks a crater into `world`. The caller tells the simulation about the craters
    /// ([`ImpactEvent::carved_region`]) and the targets about their wounds.
    pub fn step(
        &mut self,
        world: &mut VoxelWorld,
        materials: &MaterialRegistry,
        targets: &[TargetHitbox],
    ) -> Vec<ImpactEvent> {
        self.steps += 1;
        self.segments.clear();
        let defs = Arc::clone(&self.defs);
        let floor_m = f64::from(world.bounds().min.0.y) * f64::from(VOXEL_SIZE_M);
        let mut impacts = Vec::new();
        let mut flying = std::mem::take(&mut self.active);
        flying.retain_mut(|p| {
            let Some(def) = defs.get(p.def_idx) else {
                return false;
            };
            fly(p, def);
            let hit = sweep(p, world, materials, targets);
            let (to_m, share) = match &hit {
                Some(h) => (h.at_m, h.share),
                None => (p.pos_m, 1.0),
            };
            self.segments.push(FlightSegment {
                projectile: p.id,
                def_idx: p.def_idx,
                flown_m: p.flown_m - p.pos_m.distance(p.prev_pos_m),
                from_m: p.prev_pos_m,
                to_m,
                share: share as f32,
            });
            let Some(hit) = hit else {
                return p.age_s < MAX_AGE_S && p.pos_m.y > floor_m;
            };
            let kind = match hit.what {
                // The edge of what is loaded: nobody knows what is there.
                Struck::Unloaded => return false,
                Struck::Target(id) => ImpactKind::Entity {
                    id,
                    damage: def.damage,
                    is_emp: def.kind == ProjectileKind::Emp,
                    impulse_n_s: p.vel_m_s * f64::from(def.mass_kg),
                },
                Struck::Voxel(voxel) => ImpactKind::Voxel {
                    material: world.get(voxel).material(),
                    carved_voxels: carve_crater(
                        world,
                        materials,
                        &Crater {
                            voxel,
                            at_m: hit.at_m,
                            dir: p.vel_m_s.normalize_or_zero(),
                            radius_m: def.crater_radius_m,
                            penetration_mohs: def.penetration_mohs,
                            seed: derive_seed(self.seed, &[p.id]),
                        },
                    ),
                },
            };
            impacts.push(ImpactEvent {
                projectile: p.id,
                def_idx: p.def_idx,
                owner: p.owner,
                position_m: hit.at_m,
                normal: hit.normal,
                velocity_m_s: p.vel_m_s,
                share: share as f32,
                tracer_color_srgb: def.tracer_color_srgb,
                kind,
            });
            false
        });
        self.active = flying;
        impacts
    }
}

/// One step of the flight. The drag is taken implicitly, so it slows and never turns around.
fn fly(p: &mut Projectile, def: &ProjectileDef) {
    p.prev_pos_m = p.pos_m;
    p.vel_m_s.y -= f64::from(GRAVITY_M_S2 * def.gravity_scale) * BALLISTICS_DT_S;
    let drag = f64::from(def.drag_coeff) * p.vel_m_s.length() * BALLISTICS_DT_S;
    p.vel_m_s /= 1.0 + drag;
    p.pos_m += p.vel_m_s * BALLISTICS_DT_S;
    p.age_s += BALLISTICS_DT_S;
    p.flown_m += p.pos_m.distance(p.prev_pos_m);
}

enum Struck {
    Voxel(VoxelPos),
    Unloaded,
    Target(ActorId),
}

struct SweepHit {
    what: Struck,
    at_m: DVec3,
    normal: Vec3,
    /// Share of the step.
    share: f64,
}

/// Whether a projectile stops at `v`: solids and loose ground, not gases and liquids.
fn stops(materials: &MaterialRegistry, v: Voxel) -> bool {
    materials
        .get(v.material())
        .is_some_and(|m| matches!(m.phase, Phase::Solid | Phase::Granular))
}

/// Distance in metres from `from_m` along the unit vector `dir` to the first voxel that stops a
/// projectile, up to `max_m`. Where a streamed world is not loaded counts as solid.
pub fn line_of_fire_m(
    world: &VoxelWorld,
    materials: &MaterialRegistry,
    from_m: DVec3,
    dir: Vec3,
    max_m: f32,
) -> Option<f32> {
    let policy = unloaded_policy(world);
    let solid = |v| stops(materials, v);
    raycast_with(world, from_m.as_vec3(), dir, max_m, solid, policy).map(|h| h.distance_m)
}

fn unloaded_policy(world: &VoxelWorld) -> UnloadedPolicy {
    if world.edits_need_loaded() {
        UnloadedPolicy::Hit
    } else {
        UnloadedPolicy::Air
    }
}

/// The first thing on the way of the last step: every voxel the way crosses is looked at, and
/// every target.
fn sweep(
    p: &Projectile,
    world: &VoxelWorld,
    materials: &MaterialRegistry,
    targets: &[TargetHitbox],
) -> Option<SweepHit> {
    let way = p.pos_m - p.prev_pos_m;
    let length_m = way.length();
    let dir = way.try_normalize()?;
    let back = -dir.as_vec3();
    let voxel = raycast_with(
        world,
        p.prev_pos_m.as_vec3(),
        dir.as_vec3(),
        length_m as f32,
        |v| stops(materials, v),
        unloaded_policy(world),
    )
    .map(|h| {
        let known = !world.edits_need_loaded() || world.is_loaded(h.voxel.chunk());
        SweepHit {
            what: if known {
                Struck::Voxel(h.voxel)
            } else {
                Struck::Unloaded
            },
            at_m: p.prev_pos_m + dir * f64::from(h.distance_m),
            // A step that began inside the voxel entered through no face.
            normal: h.normal.as_vec3().try_normalize().unwrap_or(back),
            share: (f64::from(h.distance_m) / length_m).min(1.0),
        }
    });
    let target = targets
        .iter()
        .filter(|t| t.id != p.owner)
        .filter_map(|t| Some((segment_vs_capsule(p.prev_pos_m, way, t)?, t)))
        // Two at the same distance: the lower id.
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.id.cmp(&b.1.id)))
        .map(|(share, t)| {
            let at_m = p.prev_pos_m + way * share;
            let core = (t.half_height_m - t.radius_m).max(0.0);
            let axis = t.center_m + DVec3::Y * (at_m.y - t.center_m.y).clamp(-core, core);
            SweepHit {
                what: Struck::Target(t.id),
                at_m,
                normal: (at_m - axis).as_vec3().try_normalize().unwrap_or(back),
                share,
            }
        });
    match (voxel, target) {
        (Some(v), Some(t)) => Some(if t.share < v.share { t } else { v }),
        (v, t) => v.or(t),
    }
}

/// The share (0 to 1) of the way `way` from `from` at which it first touches the capsule `t`
/// (0 if it begins inside).
fn segment_vs_capsule(from: DVec3, way: DVec3, t: &TargetHitbox) -> Option<f64> {
    let core = (t.half_height_m - t.radius_m).max(0.0);
    let rel = from - t.center_m;
    let r2 = t.radius_m * t.radius_m;
    let nearest = rel - DVec3::Y * rel.y.clamp(-core, core);
    if nearest.length_squared() <= r2 {
        return Some(0.0);
    }
    // The first root of |o + s d|² = r².
    let enter = |o: DVec3, d: DVec3| -> Option<f64> {
        let (a, b, c) = (d.length_squared(), o.dot(d), o.length_squared() - r2);
        let disc = b * b - a * c;
        if a <= 0.0 || disc < 0.0 {
            return None;
        }
        let s = (-b - disc.sqrt()) / a;
        (0.0..=1.0).contains(&s).then_some(s)
    };
    let side =
        enter(rel.with_y(0.0), way.with_y(0.0)).filter(|s| (rel.y + way.y * s).abs() <= core);
    let caps = [core, -core].map(|y| enter(rel - DVec3::Y * y, way));
    [side, caps[0], caps[1]]
        .into_iter()
        .flatten()
        .min_by(f64::total_cmp)
}

/// A crater to break.
struct Crater {
    /// The voxel that was hit: it goes if anything does.
    voxel: VoxelPos,
    /// Where the projectile hit, world metres.
    at_m: DVec3,
    /// Which way it flew (a unit vector).
    dir: DVec3,
    radius_m: f32,
    penetration_mohs: f32,
    seed: u64,
}

/// Breaks the crater into the world: near the hit everything that is not too hard goes, further
/// out a hash per voxel makes the rim ragged, narrower in harder material. Liquids and gases stay.
fn carve_crater(
    world: &mut VoxelWorld,
    materials: &MaterialRegistry,
    crater: &Crater,
) -> Vec<CarvedVoxel> {
    let size_m = f64::from(VOXEL_SIZE_M);
    let centre = crater.at_m / size_m + crater.dir * CRATER_DEPTH_VOXELS;
    let radius = f64::from(crater.radius_m) / size_m;
    // A small crater may miss the middle of the voxel that was hit.
    let hit = crater.voxel.0;
    let lo = (centre - radius).floor().as_ivec3().min(hit);
    let hi = (centre + radius).floor().as_ivec3().max(hit);
    let mut carved = Vec::new();
    for z in lo.z..=hi.z {
        for y in lo.y..=hi.y {
            for x in lo.x..=hi.x {
                let at = IVec3::new(x, y, z);
                let pos = VoxelPos(at);
                let voxel = world.get(pos);
                if !stops(materials, voxel) {
                    continue;
                }
                let hardness = materials
                    .get(voxel.material())
                    .and_then(|m| m.hardness_mohs)
                    .filter(|h| *h <= crater.penetration_mohs);
                let Some(hardness) = hardness else {
                    continue;
                };
                let share = ((at.as_dvec3() + 0.5 - centre).length() / radius) as f32;
                let reach = rim_reach(crater, at, hardness);
                let inside = at == hit || share <= reach;
                // A chunk that is not loaded refuses the edit.
                if inside && world.set(pos, Voxel::AIR) {
                    carved.push(CarvedVoxel { pos, voxel });
                }
            }
        }
    }
    carved
}

/// How far the crater reaches in the direction of voxel `at`, as a share of its radius.
fn rim_reach(crater: &Crater, at: IVec3, hardness_mohs: f32) -> f32 {
    let parts = at.to_array().map(|v| v as u32 as u64);
    let hash = derive_seed(crater.seed, &parts);
    let ragged = (hash >> 40) as f32 / (1u32 << 24) as f32;
    let resistance = hardness_mohs / crater.penetration_mohs.max(f32::EPSILON);
    CRATER_CORE + (1.0 - CRATER_CORE) * ragged * (1.0 - RIM_HARDNESS_LOSS * resistance)
}
