//! Building pieces: snapping, exact mass, the placed mark, refusals, and walking through them.
#![allow(clippy::expect_used)] // test helpers, not `#[test]` functions

use cw_core::coords::VoxelPos;
use cw_core::glam::{DVec3, IVec3};
use cw_core::ids::MaterialId;
use cw_data::{
    BuildingPieceDef, BuildingPieceRegistry, MaterialRegistry, MicroShape, Phase, PlayerData,
    piece_voxels,
};
use cw_game::{
    Aim, BodyBox, Inventory, Mode, PiecePose, Player, PlayerInput, StampBlock, StampEnv,
    pick_support, plan_stamp, snap_piece, stamp_piece,
};
use cw_physics::{MaterialClasses, NoWater};
use cw_sim::SimEvent;
use cw_voxel::{UnloadedPolicy, Voxel, VoxelBounds, VoxelWorld};

/// Top of the natural ground, voxels.
const GROUND: i32 = 40;

struct Site {
    world: VoxelWorld,
    materials: MaterialRegistry,
    pieces: BuildingPieceRegistry,
}

fn p(x: i32, y: i32, z: i32) -> VoxelPos {
    VoxelPos::new(x, y, z)
}

impl Site {
    fn new() -> Self {
        let materials = MaterialRegistry::load_bundled().expect("materials");
        let mut world = VoxelWorld::new(VoxelBounds::new(p(0, 0, 0), p(256, 160, 256)));
        let rock = Voxel::from_material(materials.id_of("granite").expect("granite"));
        world.fill_box(p(0, 0, 0), p(256, GROUND, 256), rock);
        Self {
            world,
            materials,
            pieces: BuildingPieceRegistry::load_bundled().expect("pieces"),
        }
    }

    fn piece(&self, name: &str) -> BuildingPieceDef {
        let i = self.pieces.index_of(name).expect("a piece");
        self.pieces.get(i).expect("a piece").clone()
    }

    fn id(&self, name: &str) -> MaterialId {
        self.materials.id_of(name).expect("a material")
    }

    fn stamp(
        &mut self,
        name: &str,
        at: (i32, i32, i32),
        rot: u8,
        payer: Option<&mut Inventory>,
    ) -> Result<(usize, SimEvent), StampBlock> {
        let (def, stone) = (self.piece(name), self.id("limestone"));
        let env = StampEnv {
            registry: &self.materials,
            displace: None,
            body: None,
        };
        let pose = PiecePose {
            anchor: p(at.0, at.1, at.2),
            rot_quarter_turns: rot,
        };
        stamp_piece(&mut self.world, &env, &def, pose, Some(stone), payer)
            .map(|(plan, event)| (plan.fill.len(), event))
    }

    /// The anchor of the piece aimed from `eye` at `target`, both in voxels.
    fn snap(&self, name: &str, rot: u8, eye: DVec3, target: DVec3) -> IVec3 {
        let aim = Aim {
            eye_m: eye * 0.1,
            forward: (target - eye).normalize().as_vec3(),
        };
        let reg = &self.materials;
        let hit = pick_support(&self.world, reg, &aim, 30.0, UnloadedPolicy::Air).expect("a hit");
        let pose = snap_piece(&self.world, reg, &self.piece(name), rot, &aim, &hit);
        pose.expect("a pose").anchor.0
    }

    fn placed(&self) -> usize {
        let all = (0..256).flat_map(|z| (0..160).map(move |y| (y, z)));
        all.map(|(y, z)| {
            let row = (0..256).filter(|&x| self.world.get(p(x, y, z)).is_placed());
            row.count()
        })
        .sum()
    }
}

#[test]
fn a_stamp_takes_the_exact_mass_and_marks_every_voxel() {
    let mut site = Site::new();
    let stone = site.id("limestone");
    let each_mg = site.materials.voxel_mass_mg(stone);
    let names: Vec<String> = site.pieces.iter().map(|d| d.name.clone()).collect();
    let start_mg = 20_000 * each_mg;
    let mut pack = Inventory::new();
    pack.add(stone, start_mg).expect("room");
    let mut laid = 0;
    for (i, name) in names.iter().enumerate() {
        // One slot apart: the widest piece is 20 voxels across.
        let at = (10 + 24 * i as i32, GROUND, 50);
        let rot = i as u8;
        let (count, event) = site.stamp(name, at, rot, Some(&mut pack)).expect("stamped");
        let cells = piece_voxels(&site.piece(name), rot);
        assert_eq!(count, cells.len(), "{name}");
        laid += count;
        let SimEvent::VoxelsAdded { region } = event else {
            panic!("{event:?}");
        };
        for c in cells {
            let pos = VoxelPos(IVec3::new(at.0, at.1, at.2) + IVec3::from_array(c));
            let v = site.world.get(pos);
            assert!(v.is_placed() && v.material() == stone);
            assert!(region.min.0.cmple(pos.0).all() && region.max.0.cmpgt(pos.0).all());
        }
        assert_eq!(pack.material_mg(stone) + laid as u64 * each_mg, start_mg);
    }
    assert_eq!(site.placed(), laid, "nothing else was marked");
}

#[test]
fn only_what_was_free_is_paid_for() {
    let mut site = Site::new();
    let stone = site.id("limestone");
    let each_mg = site.materials.voxel_mass_mg(stone);
    let mut pack = Inventory::new();
    pack.add(stone, 1200 * each_mg).expect("room");
    // Half of the wall is in the ground.
    let sunk = site.stamp("wall", (50, GROUND - 10, 50), 0, Some(&mut pack));
    assert_eq!(sunk.expect("stamped").0, 600);
    // A wall across its end shares 3 x 3 voxels per row with it, down to the ground.
    let across = site.stamp("wall", (50, GROUND - 10, 50), 3, Some(&mut pack));
    assert_eq!(across.expect("stamped").0, (20 - 3) * 3 * 10);
    assert_eq!(pack.material_mg(stone), (1200 - 600 - 510) * each_mg);
    // Once more there is nothing left to fill.
    let again = site.stamp("wall", (50, GROUND - 10, 50), 0, Some(&mut pack));
    assert_eq!(again.expect_err("full"), StampBlock::Occupied);
}

#[test]
fn too_little_mass_changes_nothing() {
    let mut site = Site::new();
    let stone = site.id("limestone");
    let need_mg = 1200 * site.materials.voxel_mass_mg(stone);
    let mut pack = Inventory::new();
    pack.add(stone, need_mg - 1).expect("room");
    let hash = site.world.content_hash();
    let e = site.stamp("wall", (50, GROUND, 50), 0, Some(&mut pack));
    let have_mg = need_mg - 1;
    assert_eq!(
        e.expect_err("short"),
        StampBlock::NotEnough { have_mg, need_mg }
    );
    assert_eq!(site.world.content_hash(), hash);
    assert_eq!(pack.material_mg(stone), have_mg);
    pack.add(stone, 1).expect("room");
    assert!(
        site.stamp("wall", (50, GROUND, 50), 0, Some(&mut pack))
            .is_ok()
    );
    assert_eq!(pack.mass_mg(), 0);
}

#[test]
fn plants_make_way_into_the_pack_and_water_is_not_built_over() {
    let mut site = Site::new();
    let plant = |m: &cw_data::Material| m.detail.micro_shape != MicroShape::None;
    let (grass, _) = (site.materials.iter())
        .find(|(_, m)| plant(m))
        .expect("a plant");
    site.world.fill_box(
        p(50, GROUND, 50),
        p(60, GROUND + 1, 53),
        Voxel::from_material(grass),
    );
    let stone = site.id("limestone");
    let each_mg = site.materials.voxel_mass_mg(stone);
    let mut pack = Inventory::new();
    pack.add(stone, 1200 * each_mg).expect("room");
    let (count, _) = site
        .stamp("wall", (50, GROUND, 50), 0, Some(&mut pack))
        .expect("stamped");
    assert_eq!(count, 1200);
    assert_eq!(
        pack.material_mg(grass),
        30 * site.materials.voxel_mass_mg(grass)
    );
    assert_eq!(pack.material_mg(stone), 0);
    // Without a way to displace it, liquid refuses the piece.
    let liquid = |m: &cw_data::Material| m.phase == Phase::Liquid;
    let (water, _) = site
        .materials
        .iter()
        .find(|(_, m)| liquid(m))
        .expect("water");
    site.world
        .set(p(105, GROUND, 51), Voxel::from_material(water));
    let e = site.stamp("wall", (100, GROUND, 50), 0, None);
    assert_eq!(e.expect_err("wet"), StampBlock::NoRoomForLiquid);
}

#[test]
fn refusals_have_reasons() {
    let site = Site::new();
    let def = site.piece("wall");
    let pose = |x, y| PiecePose {
        anchor: p(x, y, 50),
        rot_quarter_turns: 0,
    };
    let mut env = StampEnv {
        registry: &site.materials,
        displace: None,
        body: None,
    };
    let plan = |env: &StampEnv<'_>, pose, material| {
        plan_stamp(&site.world, env, &def, pose, material).expect_err("refused")
    };
    let stone = Some(site.id("limestone"));
    assert_eq!(plan(&env, pose(50, GROUND), None), StampBlock::NoSelection);
    let (loose, _) = (site.materials.iter())
        .find(|(_, m)| m.phase == Phase::Granular)
        .expect("loose ground");
    assert_eq!(
        plan(&env, pose(50, GROUND), Some(loose)),
        StampBlock::NotSolid
    );
    assert_eq!(plan(&env, pose(240, GROUND), stone), StampBlock::NotLoaded);
    let feet = DVec3::new(6.0, 0.1 * f64::from(GROUND), 5.1);
    env.body = Some(BodyBox {
        min_m: feet - DVec3::new(0.3, 0.0, 0.3),
        max_m: feet + DVec3::new(0.3, 1.8, 0.3),
    });
    assert_eq!(plan(&env, pose(50, GROUND), stone), StampBlock::InsideBody);
}

#[test]
fn pieces_snap_flush_to_what_was_built() {
    let mut site = Site::new();
    let g = f64::from(GROUND);
    // On the ground: on the grid, whatever the exact point.
    let eye = DVec3::new(60.0, g + 17.0, 20.0);
    for x in [58.0, 60.0, 62.0] {
        let at = site.snap("floor_slab", 0, eye, DVec3::new(x, g, 60.0));
        assert_eq!(at, IVec3::new(50, GROUND, 50));
    }
    site.stamp("floor_slab", (50, GROUND, 50), 0, None)
        .expect("a slab");
    // Aimed at a side of the slab, the next one continues it without a gap.
    let near = site.snap("floor_slab", 0, eye, DVec3::new(60.0, g + 1.0, 50.0));
    assert_eq!(near, IVec3::new(50, GROUND, 30));
    let east = DVec3::new(100.0, g + 10.0, 60.0);
    let side = site.snap("floor_slab", 0, east, DVec3::new(70.0, g + 1.0, 60.0));
    assert_eq!(side, IVec3::new(70, GROUND, 50));
    // Walls stand on the slab, at its edges.
    let top = |x, z| DVec3::new(x, g + 2.0, z);
    let front = site.snap("wall", 0, eye, top(60.0, 51.5));
    assert_eq!(front, IVec3::new(50, GROUND + 2, 50));
    let back = site.snap("wall", 2, eye, top(60.0, 68.5));
    assert_eq!(back, IVec3::new(50, GROUND + 2, 50));
    site.stamp("wall", (50, GROUND + 2, 50), 0, None)
        .expect("a wall");
    // At the end of a wall the next one goes on, on the same floor.
    site.stamp("floor_slab", (70, GROUND, 50), 0, None)
        .expect("a slab");
    let far = DVec3::new(100.0, g + 12.0, 51.5);
    let next = site.snap("window_wall", 0, far, DVec3::new(70.0, g + 12.0, 51.5));
    assert_eq!(next, IVec3::new(70, GROUND + 2, 50));
    // On top of the wall the ceiling.
    let above = DVec3::new(60.0, g + 60.0, 51.0);
    let roof = site.snap("floor_slab", 0, above, DVec3::new(60.0, g + 22.0, 51.5));
    assert_eq!(roof.y, GROUND + 22);
}

#[test]
fn natural_ground_is_levelled_to_the_grid_and_plants_are_seen_through() {
    let mut site = Site::new();
    let rock = site.world.get(p(1, 1, 1));
    site.world
        .fill_box(p(0, GROUND, 0), p(256, GROUND + 1, 256), rock);
    let eye = DVec3::new(60.0, f64::from(GROUND) + 18.0, 20.0);
    let target = DVec3::new(60.0, f64::from(GROUND) + 1.0, 60.0);
    assert_eq!(site.snap("pillar", 0, eye, target).y, GROUND);
    let (grass, _) = (site.materials.iter())
        .find(|(_, m)| m.detail.micro_shape != MicroShape::None)
        .expect("a plant");
    let before = site.snap("wall", 0, eye, target);
    let blades = Voxel::from_material(grass);
    site.world
        .fill_box(p(0, GROUND + 1, 30), p(256, GROUND + 4, 70), blades);
    assert_eq!(site.snap("wall", 0, eye, target), before);
}

/// Walks a real body for `s` seconds from `feet` (voxels) towards +z; returns its feet in voxels.
fn walk(site: &Site, feet: DVec3, s: f64) -> DVec3 {
    let data = PlayerData::load_bundled().expect("player");
    let mut player = Player::new(&data, feet * 0.1, Mode::Survival);
    let classes = MaterialClasses::from_registry(&site.materials);
    let input = PlayerInput {
        forward: 1.0,
        ..PlayerInput::default()
    };
    for _ in 0..(s / 0.05) as usize {
        player.tick(&input, &site.world, &classes, &NoWater, &[], 0.05);
    }
    player.body().position_m * 10.0
}

#[test]
fn a_body_walks_through_the_doorway_and_up_the_stairs_but_not_through_a_window() {
    let mut site = Site::new();
    let g = f64::from(GROUND);
    let start = DVec3::new(60.0, g, 40.0);
    site.stamp("doorway", (50, GROUND, 50), 0, None)
        .expect("a doorway");
    assert!(walk(&site, start, 3.0).z > 60.0, "through the doorway");
    let mut site = Site::new();
    site.stamp("window_wall", (50, GROUND, 50), 0, None)
        .expect("a window");
    assert!(walk(&site, start, 3.0).z < 50.0, "the sill stops");
    let mut site = Site::new();
    site.stamp("stairs", (50, GROUND, 50), 0, None)
        .expect("stairs");
    site.stamp("floor_slab", (50, GROUND + 18, 70), 0, None)
        .expect("a landing");
    let up = (1..80)
        .map(|i| walk(&site, DVec3::new(56.0, g, 40.0), 0.1 * f64::from(i)))
        .find(|feet| (74.0..88.0).contains(&feet.z));
    let up = up.expect("reaches the landing");
    assert!((up.y - (g + 20.0)).abs() < 0.2, "{up:?}");
}
