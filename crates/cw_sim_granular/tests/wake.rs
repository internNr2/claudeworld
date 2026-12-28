//! Waking: a granular chunk that sleeps is woken by an edit in the neighbouring chunk that
//! undermines it, and is not woken by edits that cannot matter.
#![allow(clippy::expect_used)]

use cw_core::coords::{ChunkPos, VoxelPos};
use cw_data::MaterialRegistry;
use cw_sim::{Sim, SimContext, SoilMoisture, Subsystem, WakePolicy};
use cw_sim_granular::{Granular, GranularHandle};
use cw_voxel::{Voxel, VoxelBounds, VoxelWorld};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

fn setup() -> (Sim, VoxelWorld, MaterialRegistry, Voxel, Voxel) {
    let reg = MaterialRegistry::load_bundled().expect("bundled materials");
    let mut world = VoxelWorld::new(VoxelBounds::new(
        VoxelPos::new(-64, -64, -64),
        VoxelPos::new(128, 128, 128),
    ));
    let granite = Voxel::from_material(reg.id_of("granite").expect("granite"));
    let sand = Voxel::from_material(reg.id_of("sand").expect("sand"));
    world.fill_box(
        VoxelPos::new(-32, -32, -32),
        VoxelPos::new(96, 0, 96),
        granite,
    );
    let mut sim = Sim::new(3);
    sim.add_subsystem(Box::new(Granular::new()), 1);
    (sim, world, reg, sand, granite)
}

fn settle(sim: &mut Sim, world: &mut VoxelWorld, reg: &MaterialRegistry) {
    for _ in 0..60 {
        sim.tick(world, reg);
    }
}

#[test]
fn undermining_edit_in_the_neighbour_chunk_wakes_a_sleeping_chunk() {
    let (mut sim, mut world, reg, sand, _) = setup();
    // A flat sand slab straddling the border between chunks x = 0 and x = 1.
    world.fill_box(VoxelPos::new(20, 0, 8), VoxelPos::new(44, 4, 16), sand);
    settle(&mut sim, &mut world, &reg);
    assert!(
        !sim.active().contains(ChunkPos::new(0, 0, 0)),
        "the slab is at rest and chunk (0,0,0) sleeps"
    );
    assert_eq!(world.get(VoxelPos::new(31, 3, 12)), sand);

    // Dig away the part in chunk x = 1 (an edit at local x = 0, on the border).
    world.fill_box(
        VoxelPos::new(32, 0, 8),
        VoxelPos::new(44, 4, 16),
        Voxel::AIR,
    );
    sim.tick(&mut world, &reg);
    assert!(
        sim.active().contains(ChunkPos::new(0, 0, 0)),
        "the edit at the border woke the sleeping neighbour"
    );
    settle(&mut sim, &mut world, &reg);
    assert_ne!(
        world.get(VoxelPos::new(31, 3, 12)),
        sand,
        "the exposed sand face slid"
    );
}

#[test]
fn edit_far_from_the_border_leaves_the_neighbour_asleep() {
    let (mut sim, mut world, reg, sand, _) = setup();
    world.fill_box(VoxelPos::new(20, 0, 8), VoxelPos::new(44, 4, 16), sand);
    settle(&mut sim, &mut world, &reg);
    // A speck of sand far inside chunk x = 1, more than a chunk half away from chunk x = 0.
    world.set(VoxelPos::new(60, 10, 12), sand);
    sim.tick(&mut world, &reg);
    assert!(!sim.active().contains(ChunkPos::new(0, 0, 0)));
}

/// A subsystem that never settles: like plants, gases or water it is woken by every change of a
/// value and keeps all its chunks awake for itself.
struct Restless;

impl Subsystem for Restless {
    fn name(&self) -> &str {
        "restless"
    }

    fn tick(&mut self, _ctx: &mut SimContext<'_>) {}

    fn wake_policy(&self) -> WakePolicy {
        WakePolicy {
            reach_voxels: 0,
            own_reach_voxels: 0,
            on_value_changes: true,
        }
    }
}

/// `setup` with a [`Restless`] neighbour, a settled slab of sand and the statistics handle.
fn shared_setup() -> (Sim, VoxelWorld, MaterialRegistry, GranularHandle, Voxel) {
    let (_, mut world, reg, sand, _) = setup();
    let mut sim = Sim::new(3);
    let granular = Granular::new();
    let handle = granular.handle();
    sim.add_subsystem(Box::new(granular), 1);
    sim.add_subsystem(Box::new(Restless), 1);
    world.fill_box(VoxelPos::new(20, 0, 8), VoxelPos::new(44, 4, 16), sand);
    settle(&mut sim, &mut world, &reg);
    (sim, world, reg, handle, sand)
}

#[test]
fn chunks_awake_for_another_subsystem_only_are_not_scanned() {
    let (mut sim, mut world, reg, handle, sand) = shared_setup();
    let c = ChunkPos::new(0, 0, 0);
    assert!(sim.active().contains(c), "the other subsystem holds it");
    assert_eq!(handle.stats().scanned_chunks, 0);
    // A value of a voxel changes (what a plant or a gas does): awake, but no work for grains.
    world.set(VoxelPos::new(25, 1, 12), sand.with_aux(9));
    sim.tick(&mut world, &reg);
    assert!(sim.active().contains(c));
    assert_eq!(handle.stats().scanned_chunks, 0, "nothing granular changed");
    // A material changes: scanned again, although the chunk never went to sleep.
    world.fill_box(
        VoxelPos::new(32, 0, 8),
        VoxelPos::new(44, 4, 16),
        Voxel::AIR,
    );
    sim.tick(&mut world, &reg);
    assert!(handle.stats().scanned_chunks > 0);
    settle(&mut sim, &mut world, &reg);
    assert_ne!(world.get(VoxelPos::new(31, 3, 12)), sand, "the face slid");
    assert_eq!(handle.stats().scanned_chunks, 0, "settled again");
}

/// A moisture field that the test soaks between ticks.
struct Soaking(AtomicU32);

impl SoilMoisture for Soaking {
    fn saturation_at_voxel(&self, _x: i32, _z: i32) -> Option<f32> {
        Some(f32::from_bits(self.0.load(Ordering::Relaxed)))
    }

    fn columns_signature(&self, _x0: i32, _z0: i32, _x1: i32, _z1: i32) -> Option<u64> {
        Some(u64::from(self.0.load(Ordering::Relaxed)))
    }
}

/// Soaks a settled loam cut in steps too small to be reported as a jump. Returns the state hash
/// at the end and whether the cut failed.
fn soak(threads: usize) -> (u64, bool) {
    let run = || {
        let (_, mut world, reg, _, _) = setup();
        let loam = Voxel::from_material(reg.id_of("loam").expect("loam"));
        // 1.6 m high: stands dry, fails when saturated.
        world.fill_box(VoxelPos::new(0, 0, 0), VoxelPos::new(24, 16, 64), loam);
        let field = Arc::new(Soaking(AtomicU32::new(0.5f32.to_bits())));
        let mut sim = Sim::new(3);
        let granular = Granular::new();
        let handle = granular.handle();
        handle.set_soil_moisture(field.clone());
        sim.add_subsystem(Box::new(granular), 1);
        settle(&mut sim, &mut world, &reg);
        assert!(sim.active().is_empty(), "the damp cut stands and sleeps");
        assert_eq!(handle.stats().wedge_failures_total, 0);
        for step in 1..=50 {
            field
                .0
                .store((0.5f32 + 0.01 * step as f32).to_bits(), Ordering::Relaxed);
            for _ in 0..10 {
                sim.tick(&mut world, &reg);
            }
        }
        let failed = handle.stats().wedge_failures_total > 0;
        (sim.state_hash(&world), failed)
    };
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .expect("pool")
        .install(run)
}

#[test]
fn slowly_soaking_soil_wakes_by_itself_and_fails_the_same_on_any_thread_count() {
    let one = soak(1);
    assert!(one.1, "the soaked cut fails without any edit waking it");
    assert_eq!(one, soak(3));
    assert_eq!(one, soak(8));
}
