//! What a woken chunk scans: nothing while everything it reads is as it was, and again what a
//! change of the voxels, the chunks around it, the moisture or the roots touches.
#![allow(clippy::expect_used)] // test helpers, not `#[test]` functions

use cw_core::coords::{ChunkPos, VoxelPos};
use cw_data::MaterialRegistry;
use cw_sim::{RootCohesion, Sim, SoilMoisture};
use cw_sim_granular::{Granular, GranularHandle};
use cw_voxel::{Voxel, VoxelBounds, VoxelWorld};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

/// A uniform value the test changes between ticks: saturation or root cohesion.
struct Uniform(AtomicU32);

impl Uniform {
    fn new(v: f32) -> Arc<Self> {
        Arc::new(Self(AtomicU32::new(v.to_bits())))
    }

    fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Ordering::Relaxed);
    }

    fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
}

impl SoilMoisture for Uniform {
    fn saturation_at_voxel(&self, _x: i32, _z: i32) -> Option<f32> {
        Some(self.get())
    }
}

impl RootCohesion for Uniform {
    fn cohesion_pa_at_voxel(&self, _x: i32, _z: i32) -> f32 {
        self.get()
    }
}

struct Scene {
    world: VoxelWorld,
    sim: Sim,
    reg: MaterialRegistry,
    handle: GranularHandle,
    moisture: Arc<Uniform>,
    roots: Arc<Uniform>,
}

const CHUNK: ChunkPos = ChunkPos(cw_core::glam::IVec3::new(0, -1, 0));

impl Scene {
    /// A flat square slab of loam, one chunk thick, on granite, scanned once and at rest.
    fn new() -> Self {
        let reg = MaterialRegistry::load_bundled().expect("bundled materials");
        let mut world = VoxelWorld::new(VoxelBounds::new(
            VoxelPos::new(-192, -192, -192),
            VoxelPos::new(192, 192, 192),
        ));
        let granite = Voxel::from_material(reg.id_of("granite").expect("granite"));
        let loam = Voxel::from_material(reg.id_of("loam").expect("loam"));
        let (lo, hi) = (-96, 96);
        world.fill_box(
            VoxelPos::new(lo, -64, lo),
            VoxelPos::new(hi, -32, hi),
            granite,
        );
        world.fill_box(VoxelPos::new(lo, -32, lo), VoxelPos::new(hi, 0, hi), loam);
        let granular = Granular::new();
        let handle = granular.handle();
        let (moisture, roots) = (Uniform::new(0.9), Uniform::new(5000.0));
        handle.set_soil_moisture(moisture.clone());
        handle.set_root_cohesion(roots.clone());
        let mut sim = Sim::new(5);
        sim.add_subsystem(Box::new(granular), 1);
        for _ in 0..60 {
            sim.tick(&mut world, &reg);
        }
        assert!(sim.active().is_empty(), "at rest");
        Self {
            world,
            sim,
            reg,
            handle,
            moisture,
            roots,
        }
    }

    /// Wakes the chunk under the surface and its neighbours; returns the columns scanned.
    fn woken_scan(&mut self) -> u32 {
        self.sim.wake_around(CHUNK);
        self.sim.tick(&mut self.world, &self.reg);
        let st = self.handle.stats();
        assert!(st.scanned_chunks > 0, "awake");
        st.scanned_columns
    }
}

#[test]
fn a_woken_chunk_scans_nothing_until_a_voxel_nearby_changes() {
    let mut s = Scene::new();
    assert_eq!(s.woken_scan(), 0, "same inputs");
    // An edit in a neighbouring chunk.
    s.world.set(VoxelPos::new(33, -1, 3), Voxel::AIR);
    let n = s.woken_scan();
    assert!(n > 0 && n < 400, "{n}");
    assert_eq!(s.woken_scan(), 0);
    // A chunk that streams out and in again.
    let neighbour = ChunkPos::new(1, -1, 0);
    let chunk = s.world.remove_chunk(neighbour).expect("loaded");
    s.world.insert_chunk(neighbour, chunk);
    assert!(s.woken_scan() >= 1024, "a replaced chunk is scanned anew");
    assert_eq!(s.woken_scan(), 0);
}

#[test]
fn moisture_and_roots_are_compared_with_what_the_last_scan_saw() {
    let mut s = Scene::new();
    s.moisture.set(0.7);
    assert_eq!(s.woken_scan(), 0, "level ground holds at any saturation");
    s.roots.set(2500.0);
    assert!(s.woken_scan() >= 1024, "weaker roots scan again");
    assert_eq!(s.woken_scan(), 0, "same roots");
    // A bank that the roots hold could slip once it is wet enough: its moisture matters.
    s.roots.set(50_000.0);
    s.world.fill_box(
        VoxelPos::new(0, -8, 0),
        VoxelPos::new(16, 0, 32),
        Voxel::AIR,
    );
    while !s.sim.active().is_empty() {
        s.sim.tick(&mut s.world, &s.reg);
    }
    s.moisture.set(0.8);
    let n = s.woken_scan();
    assert!(n > 0 && n < 400, "only the bank: {n}");
    assert_eq!(s.woken_scan(), 0, "same field");
    // All soil at or below field capacity counts as dry.
    s.moisture.set(0.3);
    assert!(s.woken_scan() > 0);
    s.moisture.set(0.2);
    assert_eq!(s.woken_scan(), 0, "dry is dry");
}
