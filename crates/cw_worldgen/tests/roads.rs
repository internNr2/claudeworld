//! Real roads: the polylines of `roads.ron` stamped into the terrain as weathered roadbeds.
//!
//! The reference is a world without roads: every change must be the corridor itself, and a world
//! whose data has no roads must be bit-identical to the world before roads existed.

#![allow(clippy::expect_used)]

use cw_core::consts::{CHUNK_SIZE, VOXEL_SIZE_M};
use cw_core::coords::ChunkPos;
use cw_core::glam::{IVec3, UVec3};
use cw_core::ids::MaterialId;
use cw_data::{
    MaterialRegistry, PinnedStructure, RoadDef, RoadKind, RoadRegistry, StructureKind,
    StructureRegistry,
};
use cw_voxel::{BrickArray, Chunk, ChunkSource, Voxel};
use cw_worldgen::{
    PlanChunkSource, PropSpawn, StructureSite, WorldConfig, WorldPlan, WorldgenData,
};
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

/// Edge of the test world, m.
const WORLD_M: f32 = 1536.0;
/// Width of the test road and half of it, m.
const WIDTH_M: f32 = 4.5;
const HALF_M: f32 = WIDTH_M / 2.0;
/// Length of the test road, m.
const LENGTH_M: f32 = 300.0;

struct Fixture {
    registry: MaterialRegistry,
    plan: Arc<WorldPlan>,
    data: WorldgenData,
    /// The world with neither roads nor ruins.
    bare: PlanChunkSource,
    /// The same world with one road across it.
    road: PlanChunkSource,
    /// World position of the start of the road, m.
    at_m: (f32, f32),
}

/// A road along z from `at_m`.
fn road_def(at_m: (f32, f32)) -> RoadRegistry {
    let (x_m, z_m) = at_m;
    RoadRegistry {
        roads: vec![RoadDef {
            kind: RoadKind::Paved,
            width_m: WIDTH_M,
            material: "basalt".into(),
            shoulder_material: "clay".into(),
            points_m: vec![(x_m, z_m), (x_m, z_m + LENGTH_M)],
        }],
    }
}

/// A world of the test size with no ruins (the road corridor is then the only thing that changes).
fn lifeless(
    plan: &Arc<WorldPlan>,
    registry: &MaterialRegistry,
    data: &WorldgenData,
) -> PlanChunkSource {
    PlanChunkSource::new(plan.clone(), registry, data)
        .and_then(|s| s.with_structures(&StructureRegistry::default(), registry))
        .expect("source")
}

/// Boulders the placement puts inside the corridor of a road from `(x_m, z_m)`.
fn corridor_boulders(source: &PlanChunkSource, (x_m, z_m): (f32, f32)) -> usize {
    let mut n = 0;
    let cx = column(x_m, 0.0).0 / CHUNK_SIZE;
    let first = (z_m / 3.2) as i32..=((z_m + LENGTH_M) / 3.2) as i32;
    for cz in first {
        for dx in -2..=2 {
            n += (source.props_in_chunk(cx + dx, cz))
                .iter()
                .filter(|p| {
                    let x = p.stamp.pos_m[0];
                    let z = p.stamp.pos_m[2];
                    (x - x_m).abs() <= HALF_M + p.stamp.scale && (z_m..=z_m + LENGTH_M).contains(&z)
                })
                .count();
        }
    }
    n
}

/// A dry, vegetated stretch of ground along z that boulders stand on, `(x, z)` at its start,
/// [`LENGTH_M`] long: the corridor of the test road must have something to pave over.
fn road_spot(
    plan: &WorldPlan,
    source: &PlanChunkSource,
    data: &WorldgenData,
    sea_level_m: f32,
) -> (f32, f32) {
    let biomes = &data.biomes.biomes;
    let suitable = |x: f32, z: f32| {
        if !plan.water_level_m(x, z).is_nan() || source.surface_height_m(x, z) <= sea_level_m + 2.0
        {
            return false;
        }
        let biome = &biomes[usize::from(plan.biome_id(x, z)).min(biomes.len() - 1)];
        let cover = biome
            .ground_cover
            .as_ref()
            .map(|g| g.max_slope)
            .or_else(|| biome.berry_bushes.as_ref().map(|b| b.max_slope));
        cover.is_some_and(|max_slope| plan.slope(x, z) <= max_slope)
    };
    for step in (200..=1400).step_by(20) {
        let x = step as f32 + 0.5;
        let mut start: Option<f32> = None;
        for z in (100..=1300).step_by(2) {
            let at = z as f32 + 0.5;
            if !suitable(x, at) {
                start = None;
                continue;
            }
            let from = *start.get_or_insert(at);
            if at - from >= LENGTH_M {
                if corridor_boulders(source, (x, from)) >= 1 {
                    return (x, from);
                }
                start = None;
            }
        }
    }
    panic!("no vegetated stretch of ground with boulders in the test world");
}

fn fixture() -> &'static Fixture {
    static F: OnceLock<Fixture> = OnceLock::new();
    F.get_or_init(|| {
        let registry = MaterialRegistry::load_bundled().expect("materials");
        let data = WorldgenData::load_bundled(&registry).expect("data");
        let cfg = WorldConfig {
            seed: 7,
            size_m: (WORLD_M, WORLD_M),
            ..WorldConfig::default()
        };
        let plan = Arc::new(WorldPlan::generate(&cfg, &registry, &data).expect("plan"));
        let bare = lifeless(&plan, &registry, &data);
        let at_m = road_spot(&plan, &bare, &data, cfg.sea_level_m);
        let road = lifeless(&plan, &registry, &data)
            .with_roads(&road_def(at_m), &registry)
            .expect("roads");
        assert!(road.road_segments() > 0);
        Fixture {
            registry,
            plan,
            data,
            bare,
            road,
            at_m,
        }
    })
}

/// Voxel reader over generated chunks.
struct Voxels<'a> {
    source: &'a PlanChunkSource,
    chunks: BTreeMap<ChunkPos, Option<Chunk>>,
}

impl<'a> Voxels<'a> {
    fn new(source: &'a PlanChunkSource) -> Self {
        Self {
            source,
            chunks: BTreeMap::new(),
        }
    }

    fn get(&mut self, x: i32, y: i32, z: i32) -> Voxel {
        let c = IVec3::new(x, y, z);
        let pos = ChunkPos(c.div_euclid(IVec3::splat(CHUNK_SIZE)));
        let source = self.source;
        self.chunks
            .entry(pos)
            .or_insert_with(|| source.generate_chunk(pos))
            .as_ref()
            .map_or(Voxel::AIR, |k| {
                let l = c.rem_euclid(IVec3::splat(CHUNK_SIZE));
                k.get(UVec3::new(l.x as u32, l.y as u32, l.z as u32))
            })
    }
}

/// Voxel column whose centre is nearest to a world position.
fn column(x_m: f32, z_m: f32) -> (i32, i32) {
    (
        (x_m / VOXEL_SIZE_M).floor() as i32,
        (z_m / VOXEL_SIZE_M).floor() as i32,
    )
}

/// Highest ground row of a column, as the generator rounds the surface height.
fn ground_j(source: &PlanChunkSource, (x, z): (i32, i32)) -> i32 {
    let (xm, zm) = (
        (x as f32 + 0.5) * VOXEL_SIZE_M,
        (z as f32 + 0.5) * VOXEL_SIZE_M,
    );
    (source.surface_height_m(xm, zm) * 10.0 - 0.5).floor() as i32
}

fn id(registry: &MaterialRegistry, name: &str) -> MaterialId {
    registry.id_of(name).expect(name)
}

fn chunk_hash(c: &Option<Chunk>) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    let Some(c) = c else { return h };
    let mut arr: BrickArray = [Voxel::AIR; 512];
    for (_, b) in c.bricks() {
        b.write_to(&mut arr);
        for v in &arr {
            h = (h ^ u64::from(v.raw())).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h
}

/// Hashes of the chunks of the chunk columns the road crosses.
fn corridor_hashes(source: &PlanChunkSource, at_m: (f32, f32)) -> Vec<u64> {
    let mut out = Vec::new();
    let first = ((at_m.1 / 3.2) as i32)..=(((at_m.1 + LENGTH_M) / 3.2) as i32);
    for cz in first {
        let (x, z) = column(at_m.0, cz as f32 * 3.2 + 1.6);
        let cy = ground_j(source, (x, z)) / CHUNK_SIZE;
        for y in cy - 1..=cy + 1 {
            out.push(chunk_hash(&source.generate_chunk(ChunkPos::new(
                x / CHUNK_SIZE,
                y,
                z / CHUNK_SIZE,
            ))));
        }
    }
    out
}

#[test]
fn the_roadbed_is_stamped_along_the_polyline() {
    let f = fixture();
    let (bed, shoulder) = (id(&f.registry, "basalt"), id(&f.registry, "clay"));
    let mut vox = Voxels::new(&f.road);
    let mut bare = Voxels::new(&f.bare);
    let (x_m, z0_m) = f.at_m;
    let (mut centre, mut changed) = (0, 0);
    for k in 0..LENGTH_M as i32 - 10 {
        let z_m = z0_m + 5.0 + k as f32;
        let (x, z) = column(x_m, z_m);
        let j = ground_j(&f.road, (x, z));
        assert_eq!(vox.get(x, j, z).material(), bed, "surface at {z_m} m");
        assert_eq!(vox.get(x, j - 1, z).material(), bed, "bed at {z_m} m");
        centre += 1;
        changed += usize::from(vox.get(x, j - 1, z) != bare.get(x, j - 1, z));
    }
    assert!(centre > 250, "{centre} columns");
    assert!(
        changed * 20 >= centre * 19,
        "{changed} of {centre} columns laid"
    );

    // The outer fifth wears into the shoulder material, in patches: both show near the rim.
    let (mut kept, mut worn) = (0, 0);
    for k in 0..LENGTH_M as i32 - 10 {
        let z_m = z0_m + 5.0 + k as f32;
        let (x, z) = column(x_m + HALF_M - 0.2, z_m);
        let j = ground_j(&f.road, (x, z));
        match vox.get(x, j, z).material() {
            m if m == bed => kept += 1,
            m if m == shoulder => worn += 1,
            m => panic!("column at {z_m} m is {m:?}, not roadbed or shoulder"),
        }
    }
    assert!(kept > 20 && worn > 20, "{kept} kept, {worn} worn");

    // Outside the corridor the terrain is the world without roads.
    for k in 0..LENGTH_M as i32 - 10 {
        let z_m = z0_m + 5.0 + k as f32;
        let (x, z) = column(x_m + HALF_M + 1.0, z_m);
        let j = ground_j(&f.road, (x, z));
        for row in j - 1..=j {
            assert_eq!(
                vox.get(x, row, z).material(),
                bare.get(x, row, z).material(),
                "outside the corridor at {z_m} m"
            );
        }
    }
}

#[test]
fn plants_and_trees_keep_off_the_roadbed() {
    let f = fixture();
    let mut vox = Voxels::new(&f.road);
    let mut bare = Voxels::new(&f.bare);
    let mut cleared = 0;
    let (x_m, z0_m) = f.at_m;
    for k in 0..LENGTH_M as i32 - 10 {
        let z_m = z0_m + 5.0 + k as f32;
        let (x, z) = column(x_m, z_m);
        let j = ground_j(&f.road, (x, z));
        // Nothing stands on the bed: no plant cover, no trunk, no boulder.
        for row in j + 1..=j + 40 {
            assert!(
                vox.get(x, row, z).is_air(),
                "voxel above the bed at {z_m} m, row {row}"
            );
        }
        cleared += usize::from(!bare.get(x, j + 1, z).is_air());
    }
    assert!(cleared > 10, "{cleared} covered columns in the bare world");
}

/// The boulders of the chunks the road crosses, with their chunk columns.
fn props(source: &PlanChunkSource, at_m: (f32, f32)) -> Vec<(i32, PropSpawn)> {
    let mut out = Vec::new();
    let cx = column(at_m.0, 0.0).0 / CHUNK_SIZE;
    let first = (at_m.1 / 3.2) as i32..=((at_m.1 + LENGTH_M) / 3.2) as i32;
    for cz in first {
        for dx in -3..=3 {
            out.extend(
                (source.props_in_chunk(cx + dx, cz))
                    .into_iter()
                    .map(|p| (cz, p)),
            );
        }
    }
    out
}

#[test]
fn boulders_keep_off_the_roadbed() {
    let f = fixture();
    let inside = |p: &PropSpawn| {
        let x = p.stamp.pos_m[0];
        let z = p.stamp.pos_m[2];
        (x - f.at_m.0).abs() <= HALF_M + p.stamp.scale
            && (f.at_m.1..=f.at_m.1 + LENGTH_M).contains(&z)
    };
    let bare = props(&f.bare, f.at_m);
    let road = props(&f.road, f.at_m);
    assert!(
        bare.iter().any(|(_, p)| inside(p)),
        "the bare world needs boulders in the corridor for this to prove anything"
    );
    assert!(
        !road.iter().any(|(_, p)| inside(p)),
        "a boulder stands on the road"
    );
    // Everything else is untouched: the corridor boulders are all that was taken away.
    let kept: Vec<&(i32, PropSpawn)> = bare.iter().filter(|(_, p)| !inside(p)).collect();
    assert_eq!(kept.len(), road.len());
    for (a, b) in kept.iter().zip(&road) {
        assert_eq!(a.1.stamp, b.1.stamp);
    }
}

#[test]
fn road_chunks_are_identical_in_any_order_and_on_any_thread_count() {
    use rayon::prelude::*;
    let f = fixture();
    let (x, z) = column(f.at_m.0, f.at_m.1 + LENGTH_M * 0.5);
    let cy = ground_j(&f.road, (x, z)) / CHUNK_SIZE;
    let columns = (f.at_m.1 / 3.2) as i32..=((f.at_m.1 + LENGTH_M) / 3.2) as i32;
    let positions: Vec<ChunkPos> = (cy - 1..=cy + 1)
        .flat_map(|y| (columns.clone()).map(move |cz| (y, cz)))
        .map(|(y, cz)| ChunkPos::new(x / CHUNK_SIZE, y, cz))
        .collect();
    let hash = |pos: &ChunkPos| chunk_hash(&f.road.generate_chunk(*pos));
    let forward: Vec<u64> = positions.iter().map(hash).collect();
    let mut reversed_positions = positions.clone();
    reversed_positions.reverse();
    let mut backward: Vec<u64> = reversed_positions.iter().map(hash).collect();
    backward.reverse();
    assert_eq!(forward, backward);
    let pool = |threads: usize| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .expect("pool")
            .install(|| positions.par_iter().map(hash).collect::<Vec<u64>>())
    };
    assert_eq!(pool(1), forward);
    assert_eq!(pool(4), forward);
    assert!(
        forward
            .iter()
            .filter(|h| **h != 0xcbf2_9ce4_8422_2325)
            .count()
            > 10
    );
}

#[test]
fn a_world_without_roads_is_the_world_as_it_was() {
    let f = fixture();
    let plain = lifeless(&f.plan, &f.registry, &f.data);
    assert_eq!(plain.road_segments(), 0);
    let explicit = lifeless(&f.plan, &f.registry, &f.data)
        .with_roads(&RoadRegistry::default(), &f.registry)
        .expect("roads");
    let reference = corridor_hashes(&plain, f.at_m);
    assert_eq!(corridor_hashes(&explicit, f.at_m), reference);
    // The road world does differ: the corridor is really stamped.
    assert_ne!(corridor_hashes(&f.road, f.at_m), reference);
}

/// The ruin at `(x_m, z_m)`, alone in its world.
fn ruin_on(x_m: f32, z_m: f32) -> StructureRegistry {
    StructureRegistry {
        enabled: true,
        rules: Vec::new(),
        pinned: vec![PinnedStructure {
            x_m,
            z_m,
            width_m: 12.0,
            depth_m: 9.0,
            height_m: 4.0,
            kind: StructureKind::BunkerShell,
            wall_material: "limestone".into(),
            floor_material: "gravel".into(),
            decay: 0.3,
        }],
    }
}

#[test]
fn a_ruin_keeps_its_own_ground_in_the_middle_of_the_road() {
    let f = fixture();
    let (rx, rz) = (f.at_m.0, f.at_m.1 + LENGTH_M * 0.5);
    let ruins = ruin_on(rx, rz);
    let with_ruins = || {
        PlanChunkSource::new(f.plan.clone(), &f.registry, &f.data)
            .and_then(|s| s.with_structures(&ruins, &f.registry))
            .expect("source")
    };
    let bare = with_ruins();
    let road = with_ruins()
        .with_roads(&road_def(f.at_m), &f.registry)
        .expect("roads");
    let query = ((rx - 1.0, rz - 1.0), (rx + 1.0, rz + 1.0));
    let sites = road.structures_in_area(query.0, query.1);
    assert_eq!(sites.len(), 1, "the ruin stands");
    let site: &StructureSite = &sites[0];
    let mut road_vox = Voxels::new(&road);
    let mut bare_vox = Voxels::new(&bare);
    let (x0, z0) = site.min_xz;
    let (w, d) = site.size_xz;
    let mut checked = 0;
    for z in z0..z0 + d {
        for x in x0..x0 + w {
            for row in site.floor_j - 8..=site.floor_j + site.height_voxels + 2 {
                assert_eq!(
                    road_vox.get(x, row, z).raw(),
                    bare_vox.get(x, row, z).raw(),
                    "the ruin was drawn on at ({x}, {row}, {z})"
                );
                checked += 1;
            }
        }
    }
    assert!(checked > 10_000);
}
