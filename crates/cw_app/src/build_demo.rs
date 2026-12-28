//! `--set build_demo=1` (R18 stage 2): a small cabin of building pieces ahead of the camera, a
//! room under a gable and one under a flat roof with stairs up to it, and beside them the floor of
//! a third with the ghost of its window wall. The cabin comes from nothing, like the other demos;
//! a free camera is moved to where it shows.

use crate::ballistics_demo::tagged;
use crate::build_mode::BuildMode;
use crate::camera::FlyCamera;
use crate::industry_demo::place_m;
use crate::micro_world::{support_top_m, supports};
use cw_core::consts::VOXEL_SIZE_M;
use cw_core::coords::VoxelPos;
use cw_core::glam::{DVec3, IVec3};
use cw_core::ids::MaterialId;
use cw_data::MaterialRegistry;
use cw_game::{PiecePose, StampEnv, laid_voxel, stamp_piece};
use cw_sim::{SimEvent, VoxelBox};
use cw_voxel::VoxelWorld;

/// `--set` key of the demo.
pub const DEMO_KEY: &str = "build_demo";
/// All `--set` keys of this module (so the render settings parser skips them).
pub const KEYS: [&str; 1] = [DEMO_KEY];
/// Edge of a slab, voxels; the plan is drawn in these.
const S: i32 = 20;
/// Rows of the plan over the floor: the top of the slabs, of the walls, of the flat roof.
const ROOM: i32 = 2;
const EAVES: i32 = ROOM + S;
/// The plan: slabs along the front and in depth.
const LONG: i32 = 4;
const DEEP: i32 = 2;
/// The middle of the front stands this far ahead of the camera, m.
const AHEAD_M: f64 = 9.0;
/// How far over the camera the ground may rise under the cabin, voxels.
const RISE: i32 = 40;
/// Where a free camera goes and what it looks at, voxels of the plan.
const EYE: DVec3 = DVec3::new(70.0, 34.0, -72.0);
const LOOK_AT: DVec3 = DVec3::new(39.0, 17.0, 14.0);
/// Seconds the cabin stands before the picture (long enough to fall down, if it would).
const SETTLE_S: f64 = 4.0;
/// Tags of what it is built of.
const STONE: &str = "sedimentary";
const WOOD: &str = "wood";

/// A piece of the plan: name, minimum corner of its slot, turns, tag of the material.
type Part = (&'static str, (i32, i32, i32), u8, &'static str);

/// Walls, openings, roofs and stairs; the floor slabs come from [`LONG`] and [`DEEP`].
const PARTS: [Part; 22] = [
    // Front, back and left side.
    ("window_wall", (0, ROOM, 0), 0, STONE),
    ("doorway", (S, ROOM, 0), 0, STONE),
    ("window_wall", (2 * S, ROOM, 0), 0, STONE),
    ("wall", (0, ROOM, S), 2, STONE),
    ("window_wall", (S, ROOM, S), 2, STONE),
    ("wall", (2 * S, ROOM, S), 2, STONE),
    ("wall", (0, ROOM, 0), 3, STONE),
    ("window_wall", (0, ROOM, S), 3, STONE),
    // Between the rooms, and the right side.
    ("doorway", (S, ROOM, 0), 1, STONE),
    ("wall", (S, ROOM, S), 1, STONE),
    ("doorway", (2 * S, ROOM, 0), 1, STONE),
    ("wall", (2 * S, ROOM, S), 1, STONE),
    // The gable over the first room, the flat roof over the second.
    ("roof_slope", (0, EAVES, 0), 0, WOOD),
    ("roof_slope", (S, EAVES, 0), 0, WOOD),
    ("roof_slope", (0, EAVES, S), 2, WOOD),
    ("roof_slope", (S, EAVES, S), 2, WOOD),
    ("floor_slab", (2 * S, EAVES, 0), 0, WOOD),
    ("floor_slab", (2 * S, EAVES, S), 0, WOOD),
    // The room to come: stairs up to the flat roof and the posts at its corners.
    ("stairs", (3 * S, ROOM, S), 1, WOOD),
    ("pillar", (4 * S - 5, ROOM, 0), 1, STONE),
    ("pillar", (4 * S - 5, ROOM, 2 * S - 5), 2, STONE),
    ("pillar", (3 * S, ROOM, 2 * S - 5), 3, STONE),
];
/// The wall that is still a ghost.
const GHOST: Part = ("window_wall", (3 * S, ROOM, 0), 0, STONE);

/// The scripted cabin.
pub struct BuildDemo {
    /// Seconds since it stands.
    age_s: Option<f64>,
}

/// The plan laid into the world: turned to the camera, from its front left corner.
#[derive(Clone, Copy)]
struct Site {
    origin: IVec3,
    turns: u8,
}

impl Site {
    /// Turns a point of the plan as `cw_data::piece_voxels` turns pieces: +z goes to -x.
    fn turn(&self, at: DVec3) -> DVec3 {
        (0..self.turns).fold(at, |p, _| DVec3::new(-p.z, p.y, p.x))
    }

    /// World voxels of a point of the plan.
    fn world(&self, at: DVec3) -> DVec3 {
        self.origin.as_dvec3() + self.turn(at)
    }

    /// The pose of a slot of `slot` voxels.
    fn pose(&self, (x, y, z): (i32, i32, i32), rot: u8, slot: i32) -> PiecePose {
        let lo = IVec3::new(x, y, z).as_dvec3();
        let hi = lo + DVec3::new(f64::from(slot), 0.0, f64::from(slot));
        let corner = self.world(lo).min(self.world(hi));
        PiecePose {
            anchor: VoxelPos(corner.round().as_ivec3()),
            rot_quarter_turns: (rot + self.turns) % cw_data::QUARTER_TURNS,
        }
    }
}

impl BuildDemo {
    /// The demo if the `--set` overrides ask for it.
    pub fn from_overrides(overrides: &[(String, f32)]) -> Option<Self> {
        crate::sim_hydro::override_value(overrides, DEMO_KEY)
            .filter(|v| *v >= 0.5)
            .map(|_| Self { age_s: None })
    }

    /// The cabin has stood for a while.
    pub fn shot_ready(&self) -> bool {
        self.age_s.is_some_and(|s| s >= SETTLE_S)
    }

    /// One frame with the settled world; returns what the cabin changed in it. `walking`: the
    /// camera is the eye of a body and stays where it is.
    pub fn frame(
        &mut self,
        world: &mut VoxelWorld,
        registry: &MaterialRegistry,
        camera: &mut FlyCamera,
        mode: &mut BuildMode,
        walking: bool,
        dt_s: f64,
    ) -> Option<SimEvent> {
        if let Some(age_s) = self.age_s.as_mut() {
            *age_s += dt_s;
            return None;
        }
        self.age_s = Some(0.0);
        let site = find_site(world, registry, camera)?;
        let changed = build(world, registry, mode, &site);
        let (name, at, rot, tag) = GHOST;
        if let Some(material) = tagged(registry, tag) {
            mode.hold(name, site.pose(at, rot, S), material);
        }
        if !walking {
            show(world, registry, camera, &site);
        }
        changed.map(|region| SimEvent::VoxelsAdded { region })
    }
}

/// Ground for the cabin ahead of the camera, its floor on the highest point.
fn find_site(world: &VoxelWorld, registry: &MaterialRegistry, camera: &FlyCamera) -> Option<Site> {
    let ahead = place_m(camera, 0.0, 1.0) - camera.position_m;
    let turns = match (ahead.x.abs() > ahead.z.abs(), ahead.x > 0.0, ahead.z > 0.0) {
        (false, _, true) => 0,
        (true, false, _) => 1,
        (false, _, false) => 2,
        (true, true, _) => 3,
    };
    let voxel_m = f64::from(VOXEL_SIZE_M);
    let middle = place_m(camera, 0.0, AHEAD_M) / voxel_m;
    let mut site = Site {
        origin: IVec3::ZERO,
        turns,
    };
    let front = site.turn(DVec3::new(f64::from(LONG * S) * 0.5, 0.0, 0.0));
    // On the grid of the pieces.
    site.origin = (((middle - front) / 5.0).round() * 5.0)
        .as_ivec3()
        .with_y(0);
    let from_y = (camera.position_m.y / voxel_m) as i32 + RISE;
    let mut top = None;
    for (x, z) in columns() {
        let at = site.world(DVec3::new(f64::from(x) + 0.5, 0.0, f64::from(z) + 0.5)) * voxel_m;
        let here = support_top_m(world, registry, at.x, at.z, from_y)?;
        top = Some(top.map_or(here, |t: f64| t.max(here)));
    }
    site.origin.y = (top? / voxel_m).round() as i32;
    Some(site)
}

/// The columns under the floor of the plan.
fn columns() -> impl Iterator<Item = (i32, i32)> {
    (0..DEEP * S).flat_map(|z| (0..LONG * S).map(move |x| (x, z)))
}

/// Stamps the slabs, what stands on them and a foundation down to the ground.
fn build(
    world: &mut VoxelWorld,
    registry: &MaterialRegistry,
    mode: &BuildMode,
    site: &Site,
) -> Option<VoxelBox> {
    let env = StampEnv {
        registry,
        displace: None,
        body: None,
    };
    let mut changed: Option<VoxelBox> = None;
    let mut note = |b: VoxelBox| changed = Some(changed.map_or(b, |c| c.union(b)));
    if let Some(stone) = tagged(registry, STONE) {
        for (x, z) in columns() {
            let at = site.world(DVec3::new(f64::from(x) + 0.5, 0.0, f64::from(z) + 0.5));
            fill_down(world, registry, at.floor().as_ivec3(), stone, &mut note);
        }
    }
    let slabs = (0..DEEP).flat_map(|j| (0..LONG).map(move |i| (i * S, 0, j * S)));
    let slabs = slabs.map(|at| ("floor_slab", at, 0, STONE));
    for (name, at, rot, tag) in slabs.chain(PARTS) {
        let pieces = mode.pieces();
        let Some(def) = pieces.index_of(name).and_then(|i| pieces.get(i)) else {
            tracing::warn!(name, "build demo: the data has no such piece");
            continue;
        };
        let pose = site.pose(at, rot, def.slot_voxels());
        match stamp_piece(world, &env, def, pose, tagged(registry, tag), None) {
            Ok((_, SimEvent::VoxelsAdded { region })) => note(region),
            Ok(_) => {}
            Err(why) => tracing::warn!(name, ?why, "build demo: a piece is missing"),
        }
    }
    tracing::info!(at = ?site.origin, turns = site.turns, "build demo: the cabin stands");
    changed
}

/// Fills the column below `floor` down to what carries it.
fn fill_down(
    world: &mut VoxelWorld,
    registry: &MaterialRegistry,
    floor: IVec3,
    material: MaterialId,
    note: &mut impl FnMut(VoxelBox),
) {
    let lowest = world.bounds().min.0.y;
    let voxel = laid_voxel(registry, material);
    for y in (lowest..floor.y).rev() {
        let pos = VoxelPos(floor.with_y(y));
        if supports(registry, world.get(pos)) {
            return;
        }
        world.set(pos, voxel);
        note(VoxelBox::single(pos));
    }
}

/// Moves the camera to the front right corner, over the ground there.
fn show(world: &VoxelWorld, registry: &MaterialRegistry, camera: &mut FlyCamera, site: &Site) {
    let voxel_m = f64::from(VOXEL_SIZE_M);
    let (mut eye, look_at) = (site.world(EYE) * voxel_m, site.world(LOOK_AT) * voxel_m);
    let from_y = (eye.y / voxel_m) as i32 + RISE;
    if let Some(ground) = support_top_m(world, registry, eye.x, eye.z, from_y) {
        eye.y = eye.y.max(ground + 1.7);
    }
    let dir = (look_at - eye).normalize_or(DVec3::Z);
    camera.position_m = eye;
    camera.yaw = dir.x.atan2(dir.z) as f32;
    camera.pitch = dir.y.asin() as f32;
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_data::BuildingPieceRegistry;
    use cw_game::plan_stamp;
    use cw_voxel::{Voxel, VoxelBounds};

    /// Every direction of view gives the same cabin, complete, with room for the next wall.
    #[test]
    fn the_cabin_stands_whichever_way_the_camera_looks() {
        let registry = MaterialRegistry::load_bundled().expect("materials");
        let rock = Voxel::from_material(registry.id_of("granite").expect("granite"));
        let mut counts = Vec::new();
        for yaw_deg in [0.0, 90.0, 180.0, 270.0] {
            let corner = |v: i32| VoxelPos::new(v, v, v);
            let mut world = VoxelWorld::new(VoxelBounds::new(corner(-256), corner(256)));
            world.fill_box(corner(-256), VoxelPos::new(256, 0, 256), rock);
            let mut mode = BuildMode::new(BuildingPieceRegistry::load_bundled().expect("pieces"));
            let mut camera = FlyCamera::new(DVec3::new(0.0, 1.7, 0.0), yaw_deg, 0.0);
            let site = find_site(&world, &registry, &camera).expect("ground");
            let on = [(DEMO_KEY.to_owned(), 1.0)];
            let mut demo = BuildDemo::from_overrides(&on).expect("on");
            let walking = false;
            let event = demo.frame(&mut world, &registry, &mut camera, &mut mode, walking, 0.1);
            assert!(event.is_some() && mode.is_active());
            let around = |r: i32| (-r..r).flat_map(move |z| (-r..r).map(move |x| (x, z)));
            let placed = |(x, z)| {
                let column = (0..60).filter(|&y| world.get(VoxelPos::new(x, y, z)).is_placed());
                column.count()
            };
            counts.push(around(180).map(placed).sum::<usize>());
            // The ghost fits, but for the corners it shares with the wall and the post beside it.
            let env = StampEnv {
                registry: &registry,
                displace: None,
                body: None,
            };
            let def = mode.pieces().get(2).expect("the window wall");
            let (_, at, rot, tag) = GHOST;
            let pose = site.pose(at, rot, S);
            let plan = plan_stamp(&world, &env, def, pose, tagged(&registry, tag));
            assert_eq!(plan.expect("fits").fill.len(), 960 - 3 * 3 * 20);
            // The cabin is before the camera, which looks at it.
            let to = site.world(LOOK_AT) * 0.1 - camera.position_m;
            assert!(to.normalize().dot(camera.forward().as_dvec3()) > 0.999);
            // Its rooms are free and under a roof.
            for x in [30.0, 50.0] {
                let inside = site.world(DVec3::new(x, 10.5, 20.5)).floor().as_ivec3();
                assert!(world.get(VoxelPos(inside)).is_air());
                let roof =
                    (0..40).any(|up| world.get(VoxelPos(inside + IVec3::Y * up)).is_placed());
                assert!(roof);
            }
        }
        assert!(counts.windows(2).all(|w| w[0] == w[1]), "{counts:?}");
        assert!(BuildDemo::from_overrides(&[]).is_none());
    }
}
