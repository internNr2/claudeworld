//! Real terrain and pinned ruins: the data pack `packs/tuscany_2100` and small models.

#![allow(clippy::expect_used)]

use cw_core::consts::CHUNK_SIZE;
use cw_core::coords::{ChunkPos, VoxelPos};
use cw_core::glam::{IVec3, UVec3};
use cw_data::pack::read_ron;
use cw_data::{
    DataPack, DemRaster, MaterialRegistry, PinnedStructure, RoadRegistry, StructureKind,
    StructureRegistry, TerrainDem,
};
use cw_sim::{Sim, SimEvent, VoxelBox};
use cw_sim_structural::Structural;
use cw_voxel::{Chunk, ChunkSource, Voxel, VoxelBounds, VoxelWorld};
use cw_worldgen::{PlanChunkSource, StructureSite, WorldConfig, WorldPlan, WorldgenData};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::{Arc, OnceLock};

/// Edge of the small test world, m.
const WORLD_M: f32 = 512.0;
/// Slope of its hillside, rise over run (27 degrees).
const SLOPE: f32 = 0.5;

/// A hillside that rises from the sea in the west to the east at [`SLOPE`].
fn hillside(detail_amplitude_m: f32) -> DemRaster {
    let n = 64usize;
    DemRaster {
        spec: TerrainDem {
            image: "hillside.png".into(),
            size_m: (WORLD_M, WORLD_M),
            min_m: -30.0,
            max_m: -30.0 + SLOPE * WORLD_M,
            sea_level_m: 80.0,
            erosion_passes: 0,
            detail_amplitude_m,
        },
        pixels: (n, n),
        samples: (0..n * n)
            .map(|i| (((i % n) as f32 + 0.5) / n as f32 * 65535.0) as u16)
            .collect(),
    }
}

fn pin(x_m: f32, z_m: f32, kind: StructureKind, size_m: (f32, f32, f32)) -> PinnedStructure {
    PinnedStructure {
        x_m,
        z_m,
        width_m: size_m.0,
        depth_m: size_m.1,
        height_m: size_m.2,
        kind,
        wall_material: "limestone".into(),
        floor_material: "sandstone".into(),
        decay: 0.45,
    }
}

/// A village on the slope: houses of every kind, some of them only 2 m apart and across the
/// borders of the 64 m macro cells.
fn village() -> StructureRegistry {
    use StructureKind::{BrokenPillars, BunkerShell, Foundation, Watchtower};
    StructureRegistry {
        enabled: true,
        rules: Vec::new(),
        pinned: vec![
            pin(192.0, 192.0, BunkerShell, (20.0, 14.0, 6.6)),
            pin(192.0, 207.0, BunkerShell, (12.0, 12.0, 3.2)),
            pin(256.0, 256.0, Watchtower, (6.0, 7.0, 12.0)),
            pin(268.0, 256.0, Foundation, (12.0, 9.0, 1.6)),
            pin(320.0, 300.0, BrokenPillars, (12.0, 8.0, 4.0)),
            pin(384.0, 330.0, BunkerShell, (30.0, 24.0, 9.6)),
            // In the sea, and over the edge of the world.
            pin(20.0, 256.0, BunkerShell, (10.0, 10.0, 3.0)),
            pin(510.0, 256.0, BunkerShell, (10.0, 10.0, 3.0)),
        ],
    }
}

struct Fixture {
    registry: MaterialRegistry,
    data: WorldgenData,
    plan: Arc<WorldPlan>,
    village: PlanChunkSource,
    bare: PlanChunkSource,
}

fn config() -> WorldConfig {
    WorldConfig {
        seed: 11,
        size_m: (WORLD_M, WORLD_M),
        ..WorldConfig::default()
    }
}

fn source(
    f: (&Arc<WorldPlan>, &MaterialRegistry, &WorldgenData),
    s: &StructureRegistry,
) -> PlanChunkSource {
    PlanChunkSource::new(f.0.clone(), f.1, f.2)
        .and_then(|src| src.with_structures(s, f.1))
        .expect("source")
}

fn fixture() -> &'static Fixture {
    static F: OnceLock<Fixture> = OnceLock::new();
    F.get_or_init(|| {
        let registry = MaterialRegistry::load_bundled().expect("materials");
        let mut data = WorldgenData::load_bundled(&registry).expect("data");
        data.dem = Some(hillside(1.0));
        let plan = Arc::new(WorldPlan::generate(&config(), &registry, &data).expect("plan"));
        let village = source((&plan, &registry, &data), &village());
        let bare = source((&plan, &registry, &data), &StructureRegistry::default());
        Fixture {
            registry,
            data,
            plan,
            village,
            bare,
        }
    })
}

fn all_sites(source: &PlanChunkSource) -> Vec<StructureSite> {
    source.structures_in_area((0.0, 0.0), (WORLD_M, WORLD_M))
}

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
                k.get(c.rem_euclid(IVec3::splat(CHUNK_SIZE)).as_uvec3())
            })
    }
}

fn ground_j(source: &PlanChunkSource, x: i32, z: i32) -> i32 {
    let at = |i: i32| (i as f32 + 0.5) * 0.1;
    let h = source.surface_height_m(at(x), at(z));
    (h * 10.0 - 0.5).floor() as i32
}

fn columns(s: &StructureSite, border: i32) -> impl Iterator<Item = (i32, i32)> + use<> {
    let ((x0, z0), (w, d)) = (s.min_xz, s.size_xz);
    (z0 - border..z0 + d + border)
        .flat_map(move |z| (x0 - border..x0 + w + border).map(move |x| (x, z)))
}

fn lowest_ground(source: &PlanChunkSource, s: &StructureSite) -> i32 {
    columns(s, 0)
        .map(|(x, z)| ground_j(source, x, z))
        .min()
        .expect("columns")
}

/// The chunk columns and rows a site and its surroundings reach.
fn chunks_of(source: &PlanChunkSource, s: &StructureSite) -> (BTreeSet<(i32, i32)>, Vec<i32>) {
    let xz = columns(s, 0)
        .map(|(x, z)| (x.div_euclid(CHUNK_SIZE), z.div_euclid(CHUNK_SIZE)))
        .collect();
    let rows = (lowest_ground(source, s) - 20).div_euclid(CHUNK_SIZE)
        ..=(s.floor_j + s.height_voxels + 10).div_euclid(CHUNK_SIZE);
    (xz, rows.collect())
}

#[test]
fn the_plan_of_real_terrain_keeps_its_shape_and_is_deterministic() {
    let f = fixture();
    let plain = WorldgenData {
        dem: Some(hillside(0.0)),
        ..f.data.clone()
    };
    let plan = WorldPlan::generate(&config(), &f.registry, &plain).expect("plan");
    // Nothing eroded, lifted or rescaled the ramp; only channels are cut into it.
    let (mut close, mut n) = (0, 0);
    for i in 0..100 {
        let (x, z) = (
            120.0 + (i % 10) as f32 * 35.0,
            60.0 + (i / 10) as f32 * 40.0,
        );
        let want = 80.0 - 30.0 + SLOPE * x;
        n += 1;
        close += usize::from((plan.height_m(x, z) - want).abs() < 0.3);
    }
    assert!(close * 10 >= n * 9, "{close} of {n} points at their height");
    // Real 0 m, 60 m from the west edge, is the shore.
    let wet = |x: f32| plan.height_m(x, 256.0) < plan.water_level_m(x, 256.0);
    assert!(wet(50.0) && !wet(70.0));

    let hashes: Vec<u64> = [1, 4]
        .iter()
        .map(|&threads| {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build();
            pool.expect("pool").install(|| {
                WorldPlan::generate(&config(), &f.registry, &f.data)
                    .expect("plan")
                    .content_hash()
            })
        })
        .collect();
    assert_eq!(hashes, [f.plan.content_hash(); 2]);
}

#[test]
fn erosion_passes_wear_real_terrain_and_never_lift_it() {
    let f = fixture();
    let mut dem = hillside(1.0);
    dem.spec.erosion_passes = 10;
    let data = WorldgenData {
        dem: Some(dem),
        ..f.data.clone()
    };
    let worn = WorldPlan::generate(&config(), &f.registry, &data).expect("plan");
    let sum = |p: &WorldPlan| {
        p.height_grid()
            .data
            .iter()
            .map(|&h| f64::from(h))
            .sum::<f64>()
    };
    assert_ne!(worn.content_hash(), f.plan.content_hash());
    assert!(sum(&worn) < sum(&f.plan));
}

#[test]
fn a_model_higher_than_the_world_is_an_error() {
    let f = fixture();
    let cfg = WorldConfig {
        height_m: 256.0,
        ..config()
    };
    let e = WorldPlan::generate(&cfg, &f.registry, &f.data).expect_err("too high");
    assert!(e.to_string().contains("elevation model"), "{e}");
}

#[test]
fn a_cached_plan_knows_the_model_it_was_made_from() {
    let f = fixture();
    let dem = f.data.dem.as_ref().expect("dem");
    let path = std::env::temp_dir().join(format!("cw_dem_plan_{}.bin", std::process::id()));
    f.plan.save(&path).expect("save");
    let loaded = WorldPlan::load(&path).expect("load");
    std::fs::remove_file(&path).expect("clean up");
    assert_eq!(loaded.dem_fingerprint(), dem.fingerprint());
    assert_eq!(loaded.content_hash(), f.plan.content_hash());
    assert_ne!(hillside(1.5).fingerprint(), dem.fingerprint());
}

#[test]
fn pinned_ruins_stand_where_the_data_says() {
    let f = fixture();
    let sites = all_sites(&f.village);
    // All but the one in the sea and the one over the edge, each once.
    let data = village();
    assert_eq!(sites.len(), data.pinned.len() - 2);
    for p in &data.pinned[..6] {
        let v = |m: f32| (m * 10.0).round() as i32;
        let s = sites.iter().find(|s| s.contains_xz(v(p.x_m), v(p.z_m)));
        let s = s.expect("a site");
        assert_eq!((s.rule, s.kind), (None, p.kind));
        assert_eq!(s.size_xz, (v(p.width_m), v(p.depth_m)));
        // Any corner finds it, once, however many macro cells it reaches.
        let ((x, z), (w, d)) = (s.min_xz, s.size_xz);
        for (x, z) in [
            (x, z),
            (x + w - 1, z),
            (x, z + d - 1),
            (x + w - 1, z + d - 1),
        ] {
            let at = ((x as f32 + 0.5) * 0.1, (z as f32 + 0.5) * 0.1);
            assert_eq!(f.village.structures_in_area(at, at), vec![s.clone()]);
        }
    }
    assert!(all_sites(&f.bare).is_empty());
    let mut off = village();
    off.enabled = false;
    assert!(all_sites(&source((&f.plan, &f.registry, &f.data), &off)).is_empty());
    // The order of the file does not matter.
    let mut turned = village();
    turned.pinned.reverse();
    let mut again = all_sites(&source((&f.plan, &f.registry, &f.data), &turned));
    let mut sites = sites;
    again.sort_by_key(|s| s.min_xz);
    sites.sort_by_key(|s| s.min_xz);
    assert_eq!(again, sites);
}

#[test]
fn pinned_chunks_are_identical_in_any_order_and_on_any_thread_count() {
    let f = fixture();
    let mut chunks = BTreeSet::new();
    // The two neighbours and the tower: shared chunks and cell borders.
    for s in all_sites(&f.village).iter().take(4) {
        let (xz, rows) = chunks_of(&f.village, s);
        for (cx, cz) in xz {
            chunks.extend(rows.iter().map(|&y| ChunkPos::new(cx, y, cz)));
        }
    }
    let chunks: Vec<_> = chunks.into_iter().collect();
    let raw = |c: Option<Chunk>| -> Vec<u32> {
        let Some(c) = c else { return Vec::new() };
        let n = CHUNK_SIZE as u32;
        (0..n * n * n)
            .map(|i| c.get(UVec3::new(i % n, i / n % n, i / (n * n))).raw())
            .collect()
    };
    let reference: Vec<_> = (chunks.par_iter())
        .map(|&p| raw(f.village.generate_chunk(p)))
        .collect();
    let fresh = source((&f.plan, &f.registry, &f.data), &village());
    for threads in [1, 4] {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build();
        let mut got: Vec<_> = pool.expect("pool").install(|| {
            (chunks.par_iter().rev())
                .map(|&p| raw(fresh.generate_chunk(p)))
                .collect()
        });
        got.reverse();
        assert!(got == reference, "{threads} threads");
    }
}

/// On a slope of 27 degrees every wall and floor column reaches the ground, and everything that
/// was stamped, over all chunks, hangs together with it.
#[test]
fn footings_follow_a_steep_slope_and_nothing_floats() {
    let f = fixture();
    let limestone = f.registry.id_of("limestone").expect("limestone");
    let sites = all_sites(&f.village);
    let deepest = sites.par_iter().map(|s| {
        let mut deepest = 0;
        let (mut vox, mut bare) = (Voxels::new(&f.village), Voxels::new(&f.bare));
        for (x, z) in columns(s, 0) {
            let top = ground_j(&f.village, x, z);
            deepest = deepest.max(s.floor_j - top);
            for y in top.min(s.floor_j) - 1..=s.floor_j {
                assert!(!vox.get(x, y, z).is_air(), "gap at {x} {y} {z} under {s:?}");
            }
        }
        let (mut open, mut left) = (Vec::new(), HashSet::new());
        for (x, z) in columns(s, 12) {
            let ground = ground_j(&f.village, x, z);
            for y in ground - 6..=s.floor_j + s.height_voxels + 10 {
                let v = vox.get(x, y, z);
                if v.is_air() {
                    continue;
                }
                if v == bare.get(x, y, z) {
                    if y <= ground {
                        open.push(IVec3::new(x, y, z));
                    }
                } else if v.material() == limestone || s.contains_xz(x, z) {
                    left.insert(IVec3::new(x, y, z));
                }
            }
        }
        assert!(left.len() > 500, "{} stamped voxels", left.len());
        while let Some(p) = open.pop() {
            for d in [IVec3::X, IVec3::Y, IVec3::Z] {
                for q in [p + d, p - d] {
                    if left.remove(&q) {
                        open.push(q);
                    }
                }
            }
        }
        assert!(
            left.is_empty(),
            "{} floating in {s:?}: {:?}",
            left.len(),
            left.iter().next()
        );
        deepest
    });
    let deepest = deepest.max().expect("sites");
    assert!(deepest > 100, "the deepest footing is {deepest} voxels");
}

#[test]
fn pinned_shells_are_hollow_and_a_body_walks_in() {
    let f = fixture();
    let mut vox = Voxels::new(&f.village);
    let mut shells = 0;
    for s in all_sites(&f.village) {
        if !s.kind.is_enterable() {
            continue;
        }
        shells += 1;
        let wall = StructureSite::WALL_VOXELS;
        let ((x0, z0), (w, d)) = (s.min_xz, s.size_xz);
        // Above the rubble and below the roof the room is empty.
        for z in z0 + wall..z0 + d - wall {
            for x in x0 + wall..x0 + w - wall {
                for y in s.floor_j + 4..=s.floor_j + s.height_voxels - 3 {
                    assert!(vox.get(x, y, z).is_air(), "{x} {y} {z} in {s:?}");
                }
            }
        }
        // From 0.8 m before the doorway to 0.5 m behind the wall: head room of 1.8 m, and no
        // step higher than 0.4 m.
        let (ex, ez) = s.entrance_xz.expect("entrance");
        let (dx, dz) = match (ex - x0, ez - z0) {
            (_, k) if k < wall => (0, 1),
            (_, k) if k >= d - wall => (0, -1),
            (k, _) if k < wall => (1, 0),
            _ => (-1, 0),
        };
        let mut feet: Option<i32> = None;
        for k in -10..=8 {
            let (x, z) = (ex + dx * k, ez + dz * k);
            let mut y = s.floor_j + 10;
            while vox.get(x, y, z).is_air() {
                y -= 1;
            }
            assert!(
                (1..=18).all(|h| vox.get(x, y + h, z).is_air()),
                "no head room"
            );
            if let Some(last) = feet {
                assert!(
                    (y - last).abs() <= 4,
                    "step of {} at {k} in {s:?}",
                    y - last
                );
            }
            feet = Some(y);
        }
        assert_eq!(feet, Some(s.floor_j));
    }
    assert_eq!(shells, 4);
}

#[test]
fn trees_boulders_and_hashed_ruins_keep_clear_of_pinned_ones() {
    let f = fixture();
    let sites = all_sites(&f.village);
    let gap = |s: &StructureSite, x: i32, z: i32| {
        let of = |min: i32, len: i32, v: i32| (min - v).max(v - (min + len - 1));
        of(s.min_xz.0, s.size_xz.0, x).max(of(s.min_xz.1, s.size_xz.1, z))
    };
    let nearest = |x_m: f32, z_m: f32| {
        let (x, z) = ((x_m * 10.0).floor() as i32, (z_m * 10.0).floor() as i32);
        sites.iter().map(|s| gap(s, x, z)).min().expect("sites")
    };
    let mid = WORLD_M * 0.5;
    let trees = |src: &PlanChunkSource| src.tree_proxies_in_radius((mid, mid), 256.0, |_, _| false);
    assert!(!trees(&f.village).is_empty());
    for t in trees(&f.village) {
        assert!(nearest(t.anchor_m[0], t.anchor_m[2]) > 0);
    }
    for s in &sites {
        for (cx, cz) in chunks_of(&f.village, s).0 {
            for p in f.village.props_in_chunk(cx, cz) {
                assert!(nearest(p.stamp.pos_m[0], p.stamp.pos_m[2]) > 0);
            }
        }
    }
    // With rules as well, hashed ruins fill the gaps between the pinned ones.
    let mut both = StructureRegistry::load_bundled(&f.registry).expect("structures");
    for r in &mut both.rules {
        r.density_per_km2 = 60.0;
        r.max_slope_deg = 30.0;
    }
    both.pinned = village().pinned;
    let mixed = all_sites(&source((&f.plan, &f.registry, &f.data), &both));
    let (pinned, hashed): (Vec<_>, Vec<_>) = mixed.iter().partition(|s| s.rule.is_none());
    assert_eq!(pinned.len(), sites.len());
    for h in &hashed {
        for (x, z) in columns(h, 0) {
            assert!(pinned.iter().all(|p| gap(p, x, z) > 24));
        }
    }
    println!("{} hashed ruins between the pinned ones", hashed.len());
}

/// Clusters `(disconnected, overloaded)` the structural simulation finds in a fresh ruin.
fn unstable_clusters(
    source: &PlanChunkSource,
    registry: &MaterialRegistry,
    s: &StructureSite,
) -> (u64, u64) {
    let mut world = VoxelWorld::new(VoxelBounds::new(
        VoxelPos::new(0, 0, 0),
        VoxelPos::new(40_960, 5_120, 40_960),
    ));
    world.set_edits_need_loaded(true);
    let (mut lo, mut hi) = (IVec3::MAX, IVec3::MIN);
    let (xz, rows) = chunks_of(source, s);
    for (cx, cz) in xz {
        source.generate_column_chunks(cx, cz, &rows, &mut |p, c| {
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
        sim.tick(&mut world, registry);
    }
    let st = view.stats();
    (st.disconnected_clusters, st.overload_clusters)
}

/// The structural simulation finds nothing to drop in a fresh pinned ruin, wide halls included.
#[test]
fn pinned_ruins_stand_under_the_structural_sim() {
    let f = fixture();
    all_sites(&f.village).par_iter().for_each(|s| {
        let found = unstable_clusters(&f.village, &f.registry, s);
        assert_eq!(found, (0, 0), "{s:?}");
    });
}

/// The shipped pack as the app builds it: the real mountain, a Mediterranean cover and the
/// buildings of the map on dry land.
#[test]
fn the_tuscany_pack_makes_a_world() {
    let registry = MaterialRegistry::load_bundled().expect("materials");
    let root = cw_data::assets_dir().join("../packs/tuscany_2100");
    let pack = DataPack::open(Some(&root)).expect("pack");
    let file = |name: &str| pack.resolve(name);
    let dem = DemRaster::load_file(&file("terrain_dem.ron")).expect("dem");
    let config = WorldConfig {
        size_m: dem.spec.size_m,
        sea_level_m: dem.spec.sea_level_m,
        ..WorldConfig::default()
    };
    let data = WorldgenData {
        terrain: read_ron(&file("worldgen/terrain.ron")).expect("terrain"),
        hydrology: read_ron(&file("worldgen/hydrology.ron")).expect("hydrology"),
        biomes: read_ron(&file("worldgen/biomes.ron")).expect("biomes"),
        dem: Some(dem),
        ..WorldgenData::load_bundled(&registry).expect("data")
    };
    let plan = Arc::new(WorldPlan::generate(&config, &registry, &data).expect("plan"));
    let top = plan
        .height_grid()
        .data
        .iter()
        .fold(0.0f32, |a, &b| a.max(b))
        - config.sea_level_m;
    assert!((355.0..=372.0).contains(&top), "the summit is {top} m high");
    let mut cover = BTreeMap::new();
    for &b in &plan.biome_grid().data {
        *cover
            .entry(plan.biome_names()[usize::from(b)].as_str())
            .or_insert(0usize) += 1;
    }
    println!("cells per biome: {cover:?}");
    println!(
        "precipitation {:?}",
        plan.precipitation_grid()
            .data
            .iter()
            .fold((f32::MAX, 0.0f32), |a, &p| (a.0.min(p), a.1.max(p)))
    );
    for (cold, name) in [
        ("tundra", 0),
        ("ice_cap", 0),
        ("alpine", 0),
        ("boreal_forest", 0),
    ] {
        assert_eq!(cover.get(cold).copied().unwrap_or(0), name, "{cold}");
    }

    let ruins = StructureRegistry::load_file(&file("structures.ron"), &registry).expect("ruins");
    let source = source((&plan, &registry, &data), &ruins);
    let sites = source.structures_in_area((0.0, 0.0), config.size_m);
    println!("{} of {} buildings stand", sites.len(), ruins.pinned.len());
    assert!(sites.len() * 10 >= ruins.pinned.len() * 9);
    let near = |r: f32| {
        source
            .structures_in_area((2000.0 - r, 2000.0 - r), (2000.0 + r, 2000.0 + r))
            .len()
    };
    println!(
        "{} within 400 m of the middle, max rise {} m",
        near(400.0),
        source.max_tree_m()
    );
    assert!(near(400.0) >= 5, "ruins to guard near the start");
    // Without trees: the crowns that reach in from chunks that are not loaded would count as loose.
    // All buildings were checked once by hand; the ones around the middle keep the test short.
    let mut treeless = data.clone();
    for b in &mut treeless.biomes.biomes {
        b.trees = None;
    }
    let treeless = PlanChunkSource::new(plan.clone(), &registry, &treeless)
        .and_then(|t| t.with_structures(&ruins, &registry))
        .expect("source");
    let r = 300.0;
    let sample = source.structures_in_area((2000.0 - r, 2000.0 - r), (2000.0 + r, 2000.0 + r));
    let loose: Vec<_> = (sample.par_iter())
        .map(|s| (s, unstable_clusters(&treeless, &registry, s)))
        .filter(|(_, found)| *found != (0, 0))
        .map(|(s, found)| (found, s.min_xz, s.size_xz, s.height_voxels, s.kind))
        .collect();
    assert!(
        loose.is_empty(),
        "{} of {}: {loose:?}",
        loose.len(),
        sample.len()
    );

    // Round 19: the real streets of Porto Santo Stefano are paved into the terrain.
    let roads = RoadRegistry::load_file(&file(cw_data::ROADS_FILE), &registry).expect("roads");
    let paved = source.with_roads(&roads, &registry).expect("roads");
    assert!(
        paved.road_segments() > 900,
        "{} segments",
        paved.road_segments()
    );
    // A street in the middle of the town that no building stands on, on dry land.
    let street = (roads.roads.iter())
        .flat_map(|r| r.points_m.iter().map(move |p| (r, p)))
        .filter(|(_, p)| (p.0 - 2000.0).abs() < 300.0 && (p.1 - 2000.0).abs() < 300.0)
        .find(|(_, p)| {
            let (x, z) = (((p.0 / 0.1) as i32), ((p.1 / 0.1) as i32));
            let (xm, zm) = ((x as f32 + 0.5) * 0.1, (z as f32 + 0.5) * 0.1);
            paved.surface_height_m(xm, zm) > config.sea_level_m + 1.0
                && plan.water_level_m(xm, zm).is_nan()
                && !sample.iter().any(|s| s.contains_xz(x, z))
        })
        .expect("a street in the middle of the town");
    let (road, (px, pz)) = street;
    let (vx, vz) = ((px / 0.1) as i32, (pz / 0.1) as i32);
    let bed = registry.id_of(&road.material).expect("material");
    let mut vox = Voxels::new(&paved);
    let mut laid = 0;
    for dz in -2..=2 {
        for dx in -2..=2 {
            let (x, z) = (vx + dx, vz + dz);
            let j = ground_j(&paved, x, z);
            laid += usize::from(vox.get(x, j, z).material() == bed);
        }
    }
    assert!(laid >= 9, "{laid} of 25 columns of the street are paved");
}
