//! Procedural ruins: deterministic, seamless across chunks, founded on the ground, hollow and
//! standing on their own.

#![allow(clippy::expect_used)]

use cw_core::consts::CHUNK_SIZE;
use cw_core::coords::{ChunkPos, VoxelPos};
use cw_core::glam::{IVec3, UVec3};
use cw_data::{MaterialRegistry, StructureKind, StructureRegistry, StructureRule};
use cw_sim::{Sim, SimEvent, VoxelBox};
use cw_sim_structural::Structural;
use cw_voxel::{Chunk, ChunkSource, Voxel, VoxelBounds, VoxelWorld};
use cw_worldgen::{PlanChunkSource, StructureSite, WorldConfig, WorldPlan, WorldgenData};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

const WORLD_M: f32 = 1536.0;
const KINDS: [StructureKind; 4] = [
    StructureKind::Foundation,
    StructureKind::BunkerShell,
    StructureKind::Watchtower,
    StructureKind::BrokenPillars,
];

struct Fixture {
    registry: MaterialRegistry,
    data: WorldgenData,
    plan: Arc<WorldPlan>,
    /// A dense mix of all kinds.
    dense: PlanChunkSource,
    /// The same world without structures.
    bare: PlanChunkSource,
}

fn rule(kind: StructureKind, decay: f32) -> StructureRule {
    let height_m = match kind {
        StructureKind::Foundation => (0.8, 1.6),
        StructureKind::BunkerShell => (2.7, 3.2),
        StructureKind::Watchtower => (7.0, 10.0),
        StructureKind::BrokenPillars => (3.0, 5.0),
    };
    StructureRule {
        name: format!("{kind:?}").to_lowercase(),
        kind,
        wall_material: "limestone".into(),
        floor_material: "sandstone".into(),
        footprint_m: (4.0, 9.0),
        height_m,
        decay,
        density_per_km2: 60.0,
        max_slope_deg: 14.0,
    }
}

fn pack(decay: f32) -> StructureRegistry {
    StructureRegistry {
        enabled: true,
        rules: KINDS.iter().map(|&k| rule(k, decay)).collect(),
        pinned: Vec::new(),
    }
}

fn source_with(
    plan: &Arc<WorldPlan>,
    registry: &MaterialRegistry,
    data: &WorldgenData,
    structures: &StructureRegistry,
) -> PlanChunkSource {
    PlanChunkSource::new(plan.clone(), registry, data)
        .and_then(|s| s.with_structures(structures, registry))
        .expect("source")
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
        let dense = source_with(&plan, &registry, &data, &pack(0.5));
        let bare = source_with(&plan, &registry, &data, &StructureRegistry::default());
        Fixture {
            registry,
            data,
            plan,
            dense,
            bare,
        }
    })
}

fn all_sites(source: &PlanChunkSource) -> Vec<StructureSite> {
    source.structures_in_area((0.0, 0.0), (WORLD_M, WORLD_M))
}

/// The first `n` sites of every kind.
fn sample(source: &PlanChunkSource, n: usize) -> Vec<StructureSite> {
    let sites = all_sites(source);
    KINDS
        .iter()
        .flat_map(|&k| {
            let of_kind: Vec<_> = sites.iter().filter(|s| s.kind == k).take(n).collect();
            assert_eq!(of_kind.len(), n, "sites of kind {k:?}");
            of_kind
        })
        .cloned()
        .collect()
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
                let l: UVec3 = c.rem_euclid(IVec3::splat(CHUNK_SIZE)).as_uvec3();
                k.get(l)
            })
    }
}

/// Highest ground row of a column, as the generator rounds the surface height.
fn ground_j(x: i32, z: i32) -> i32 {
    let h = fixture()
        .dense
        .surface_height_m((x as f32 + 0.5) * 0.1, (z as f32 + 0.5) * 0.1);
    (h * 10.0 - 0.5).floor() as i32
}

fn columns(s: &StructureSite, border: i32) -> impl Iterator<Item = (i32, i32)> + use<> {
    let ((x0, z0), (w, d)) = (s.min_xz, s.size_xz);
    (z0 - border..z0 + d + border)
        .flat_map(move |z| (x0 - border..x0 + w + border).map(move |x| (x, z)))
}

/// Distance of a footprint column from the outer face of the walls.
fn edge(s: &StructureSite, x: i32, z: i32) -> i32 {
    let (dx, dz) = (x - s.min_xz.0, z - s.min_xz.1);
    dx.min(s.size_xz.0 - 1 - dx)
        .min(dz)
        .min(s.size_xz.1 - 1 - dz)
}

fn chunk_columns(s: &StructureSite) -> BTreeSet<(i32, i32)> {
    columns(s, 0)
        .map(|(x, z)| (x.div_euclid(CHUNK_SIZE), z.div_euclid(CHUNK_SIZE)))
        .collect()
}

fn chunk_rows(s: &StructureSite) -> Vec<i32> {
    ((s.floor_j - 40).div_euclid(CHUNK_SIZE)
        ..=(s.floor_j + s.height_voxels + 10).div_euclid(CHUNK_SIZE))
        .collect()
}

#[test]
fn placement_does_not_depend_on_the_query_or_the_call() {
    let f = fixture();
    let sites = all_sites(&f.dense);
    assert!(sites.len() > 40, "{} sites", sites.len());
    assert_eq!(sites, all_sites(&f.dense));
    let again = source_with(&f.plan, &f.registry, &f.data, &pack(0.5));
    assert_eq!(sites, all_sites(&again));
    // Every site is found by a query for any one of its columns.
    for s in &sites {
        let (x, z) = (s.min_xz.0 + s.size_xz.0 - 1, s.min_xz.1);
        let p = ((x as f32 + 0.5) * 0.1, (z as f32 + 0.5) * 0.1);
        assert_eq!(f.dense.structures_in_area(p, p), vec![s.clone()]);
    }
    assert!(all_sites(&f.bare).is_empty());
}

#[test]
fn ruin_chunks_are_identical_in_any_order_and_on_any_thread_count() {
    use rayon::prelude::*;
    let f = fixture();
    let mut chunks = Vec::new();
    for s in sample(&f.dense, 1) {
        for (cx, cz) in chunk_columns(&s) {
            chunks.extend(chunk_rows(&s).iter().map(|&y| ChunkPos::new(cx, y, cz)));
        }
    }
    let raw = |c: Option<Chunk>| -> Vec<u32> {
        let Some(c) = c else { return Vec::new() };
        let n = CHUNK_SIZE as u32;
        (0..n * n * n)
            .map(|i| c.get(UVec3::new(i % n, i / n % n, i / (n * n))).raw())
            .collect()
    };
    let reference: Vec<_> = chunks
        .iter()
        .map(|&p| raw(f.dense.generate_chunk(p)))
        .collect();
    let fresh = source_with(&f.plan, &f.registry, &f.data, &pack(0.5));
    for threads in [1, 4] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .expect("pool");
        let mut got: Vec<_> = pool.install(|| {
            chunks
                .par_iter()
                .rev()
                .map(|&p| raw(fresh.generate_chunk(p)))
                .collect()
        });
        got.reverse();
        assert!(got == reference, "{threads} threads");
    }
}

/// Everything a structure changes, over all its chunks, hangs together with the ground: a seam
/// between chunks or a floating piece would leave voxels that a flood from below misses.
#[test]
fn ruins_straddle_chunks_seamlessly_and_every_voxel_is_supported() {
    let f = fixture();
    let limestone = f.registry.id_of("limestone").expect("limestone");
    let mut straddling = 0;
    for s in sample(&f.dense, 3) {
        straddling += usize::from(chunk_columns(&s).len() > 1);
        let mut vox = Voxels::new(&f.dense);
        let mut bare = Voxels::new(&f.bare);
        let (y0, y1) = (s.floor_j - 40, s.floor_j + s.height_voxels + 10);
        let mut open: Vec<IVec3> = Vec::new();
        let mut left: BTreeSet<[i32; 3]> = BTreeSet::new();
        for (x, z) in columns(&s, 12) {
            for y in y0..=y1 {
                let v = vox.get(x, y, z);
                if v.is_air() {
                    continue;
                }
                if v == bare.get(x, y, z) {
                    // Natural ground carries; plants do not.
                    if y <= ground_j(x, z) {
                        open.push(IVec3::new(x, y, z));
                    }
                } else if v.material() == limestone || s.contains_xz(x, z) {
                    left.insert([x, y, z]);
                }
            }
        }
        assert!(left.len() > 500, "{} stamped voxels", left.len());
        while let Some(p) = open.pop() {
            for d in [IVec3::X, IVec3::Y, IVec3::Z] {
                for q in [p + d, p - d] {
                    if left.remove(&q.to_array()) {
                        open.push(q);
                    }
                }
            }
        }
        assert!(
            left.is_empty(),
            "{} floating voxels in {s:?}, e.g. {:?}",
            left.len(),
            left.first()
        );
    }
    assert!(straddling >= 6, "{straddling} ruins straddle chunks");
}

#[test]
fn the_footing_reaches_the_ground_under_every_column() {
    let f = fixture();
    let limestone = f.registry.id_of("limestone").expect("limestone");
    let mut raised = 0;
    for s in sample(&f.dense, 4) {
        let mut vox = Voxels::new(&f.dense);
        for (x, z) in columns(&s, 0) {
            let top = ground_j(x, z);
            for y in top.min(s.floor_j) - 3..=s.floor_j {
                assert!(!vox.get(x, y, z).is_air(), "gap at {x} {y} {z} under {s:?}");
            }
            // Under the walls the footing is embedded in the ground.
            if edge(&s, x, z) < StructureSite::WALL_VOXELS && top < s.floor_j {
                assert_eq!(vox.get(x, top, z).material(), limestone);
            }
            raised += usize::from(top + 5 < s.floor_j);
        }
    }
    assert!(raised > 100, "{raised} columns stand on a raised footing");
}

/// Without decay the shell is complete: solid walls and roof, an empty room, a doorway and
/// windows.
#[test]
fn an_intact_shell_is_hollow_with_solid_walls_and_openings() {
    let f = fixture();
    let limestone = f.registry.id_of("limestone").expect("limestone");
    let sandstone = f.registry.id_of("sandstone").expect("sandstone");
    let intact = source_with(&f.plan, &f.registry, &f.data, &pack(0.0));
    let wall = StructureSite::WALL_VOXELS;
    for s in sample(&intact, 3) {
        if !s.kind.is_enterable() {
            continue;
        }
        let mut vox = Voxels::new(&intact);
        let top = s.floor_j + s.height_voxels;
        let (mut solid, mut open) = (0usize, 0usize);
        for (x, z) in columns(&s, 0) {
            let e = edge(&s, x, z);
            for y in s.floor_j + 1..=top {
                let v = vox.get(x, y, z);
                if e < wall {
                    assert!(v.is_air() || v.material() == limestone);
                    assert_eq!(v.is_placed(), !v.is_air(), "wall at {x} {y} {z}");
                    if v.is_air() {
                        open += 1;
                    } else {
                        solid += 1;
                    }
                } else if s.kind == StructureKind::BunkerShell && y > top - 3 {
                    assert_eq!(v, Voxel::placed(limestone), "roof at {x} {y} {z}");
                } else {
                    assert!(v.is_air(), "room at {x} {y} {z} holds {v:?}");
                }
            }
            if e >= wall {
                assert_eq!(vox.get(x, s.floor_j, z), Voxel::placed(sandstone));
            }
        }
        // Doorway 11 x 21 and at least one window, through the full wall.
        assert!(open > (11 * 21 * wall) as usize, "{open} open wall voxels");
        assert!(solid > 4 * open, "{solid} solid, {open} open");
        // A body 1.8 m tall and 0.6 m wide walks in from the outside.
        let (ex, ez) = s.entrance_xz.expect("entrance");
        for (dx, dz) in (-3..=3).flat_map(|a| (-3..=3).map(move |b| (a, b))) {
            for y in 1..=18 {
                assert!(vox.get(ex + dx, s.floor_j + y, ez + dz).is_air());
            }
        }
    }
}

/// Voxels of the upper half of the walls, summed over the sites of a kind.
fn upper_wall_voxels(source: &PlanChunkSource, kind: StructureKind) -> usize {
    all_sites(source)
        .iter()
        .filter(|s| s.kind == kind)
        .take(4)
        .map(|s| {
            let mut vox = Voxels::new(source);
            columns(s, 0)
                .filter(|&(x, z)| {
                    kind == StructureKind::BrokenPillars
                        || edge(s, x, z) < StructureSite::WALL_VOXELS
                })
                .map(|(x, z)| {
                    (s.floor_j + s.height_voxels / 2 + 1..=s.floor_j + s.height_voxels)
                        .filter(|&y| !vox.get(x, y, z).is_air())
                        .count()
                })
                .sum::<usize>()
        })
        .sum()
}

#[test]
fn more_decay_leaves_less_of_the_upper_walls() {
    let f = fixture();
    let sources: Vec<_> = [0.0, 0.4, 0.9]
        .iter()
        .map(|&d| source_with(&f.plan, &f.registry, &f.data, &pack(d)))
        .collect();
    for kind in KINDS {
        let n: Vec<usize> = sources.iter().map(|s| upper_wall_voxels(s, kind)).collect();
        println!("{kind:?}: upper wall voxels {n:?} at decay 0.0, 0.4, 0.9");
        assert!(n[0] > n[1] && n[1] > n[2], "{kind:?}: {n:?}");
        assert!(n[2] * 2 < n[0], "{kind:?}: {n:?}");
    }
}

#[test]
fn trees_and_boulders_keep_out_of_ruins() {
    let f = fixture();
    let sites = all_sites(&f.dense);
    let inside = |x_m: f32, z_m: f32| {
        let (x, z) = ((x_m * 10.0).floor() as i32, (z_m * 10.0).floor() as i32);
        sites.iter().any(|s| s.contains_xz(x, z))
    };
    let trees = |src: &PlanChunkSource| {
        let mid = WORLD_M * 0.5;
        src.tree_proxies_in_radius((mid, mid), 700.0, |_, _| false)
    };
    let bare = trees(&f.bare);
    assert!(bare.iter().any(|t| inside(t.anchor_m[0], t.anchor_m[2])));
    let dense = trees(&f.dense);
    assert!(!dense.is_empty() && dense.len() < bare.len());
    assert!(!dense.iter().any(|t| inside(t.anchor_m[0], t.anchor_m[2])));
    for s in &sites {
        for (cx, cz) in chunk_columns(s) {
            for p in f.dense.props_in_chunk(cx, cz) {
                assert!(!inside(p.stamp.pos_m[0], p.stamp.pos_m[2]));
            }
        }
    }
}

/// The structural detector finds nothing to drop in a fresh ruin: no loose piece, no lintel or
/// roof beyond the strength of its material.
#[test]
fn ruins_stand_under_the_structural_sim() {
    let f = fixture();
    for s in sample(&f.dense, 2) {
        let mut world = VoxelWorld::new(VoxelBounds::new(
            VoxelPos::new(0, 0, 0),
            VoxelPos::new(16_000, 5_120, 16_000),
        ));
        world.set_edits_need_loaded(true);
        let (mut lo, mut hi) = (IVec3::MAX, IVec3::MIN);
        let rows = chunk_rows(&s);
        for (cx, cz) in chunk_columns(&s) {
            f.dense.generate_column_chunks(cx, cz, &rows, &mut |p, c| {
                lo = lo.min(p.0 * CHUNK_SIZE);
                hi = hi.max((p.0 + 1) * CHUNK_SIZE);
                match c {
                    Some(c) => {
                        world.insert_chunk(p, c);
                    }
                    None => {
                        world.mark_loaded_air(p);
                    }
                }
            });
        }
        let _ = world.take_modified();
        let _ = world.take_edited_chunks();
        let (structural, view) = Structural::new();
        let mut sim = Sim::new(7);
        sim.add_subsystem(Box::new(structural), 1);
        sim.emit(SimEvent::VoxelsAdded {
            region: VoxelBox::new(VoxelPos(lo), VoxelPos(hi)),
        });
        for _ in 0..30 {
            sim.tick(&mut world, &f.registry);
        }
        let st = view.stats();
        assert_eq!(
            (st.disconnected_clusters, st.overload_clusters),
            (0, 0),
            "{s:?}"
        );
    }
}

/// The bundled rules are on and sparse: a few ruins per km^2.
#[test]
fn bundled_ruins_are_sparse() {
    let f = fixture();
    let cfg = WorldConfig {
        seed: 3,
        size_m: (WORLD_M, WORLD_M),
        ..WorldConfig::default()
    };
    let plan = Arc::new(WorldPlan::generate(&cfg, &f.registry, &f.data).expect("plan"));
    let source = PlanChunkSource::new(plan, &f.registry, &f.data).expect("source");
    let sites = all_sites(&source);
    let per_km2 = sites.len() as f32 / (WORLD_M * WORLD_M * 1.0e-6);
    assert!(!sites.is_empty() && per_km2 < 9.0, "{per_km2} per km^2");
}
