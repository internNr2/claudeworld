//! The building pieces: the bundled file, the voxels of every piece and turn, and bad data.
#![allow(clippy::expect_used)] // test helpers, not `#[test]` functions

use cw_data::{BuildingPieceDef, BuildingPieceRegistry, DataPack, PieceShape, piece_voxels};
use std::collections::BTreeSet;
use std::path::Path;

type Cells = BTreeSet<[i32; 3]>;

fn bundled() -> BuildingPieceRegistry {
    BuildingPieceRegistry::load_bundled().expect("pieces")
}

fn piece(name: &str) -> BuildingPieceDef {
    let reg = bundled();
    let i = reg.index_of(name).expect("a piece");
    reg.get(i).expect("a piece").clone()
}

fn cells(def: &BuildingPieceDef, rot: u8) -> Cells {
    piece_voxels(def, rot).into_iter().collect()
}

/// Extent of the cells along each axis.
fn extent(cells: &Cells) -> [(i32, i32); 3] {
    [0, 1, 2].map(|a| {
        let along = || cells.iter().map(|c| c[a]);
        (
            along().min().expect("cells"),
            along().max().expect("cells") + 1,
        )
    })
}

/// Cells reached from the first one through shared faces.
fn connected(cells: &Cells) -> usize {
    let mut open: Vec<[i32; 3]> = cells.first().copied().into_iter().collect();
    let mut seen: Cells = open.iter().copied().collect();
    while let Some(c) = open.pop() {
        for axis in 0..3 {
            for step in [-1, 1] {
                let mut n = c;
                n[axis] += step;
                if cells.contains(&n) && seen.insert(n) {
                    open.push(n);
                }
            }
        }
    }
    seen.len()
}

#[test]
fn every_bundled_piece_is_one_solid_body_in_all_four_turns() {
    let reg = bundled();
    let names: Vec<&str> = reg.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "wall",
            "doorway",
            "window_wall",
            "floor_slab",
            "pillar",
            "stairs",
            "roof_slope",
            "thin_wall",
            "barricade",
            "thin_floor"
        ]
    );
    for def in reg.iter() {
        assert!(matches!(def.snap_voxels, 5 | 10), "{}", def.name);
        let first = cells(def, 0);
        assert!(!first.is_empty());
        for rot in 0..4 {
            let list = piece_voxels(def, rot);
            let set = cells(def, rot);
            assert_eq!(list.len(), set.len(), "{} {rot}: a voxel twice", def.name);
            assert_eq!(set.len(), first.len());
            assert_eq!(connected(&set), set.len(), "{} {rot}: in parts", def.name);
            assert_eq!(list, piece_voxels(def, rot + 4));
            let (w, h, d) = def.size_voxels;
            let (w, d) = if rot % 2 == 0 { (w, d) } else { (d, w) };
            let ext = extent(&set);
            let size = ext.map(|(lo, hi)| hi - lo);
            assert_eq!(size, [w, h, d].map(i32::from), "{} {rot}", def.name);
            let slot = def.slot_voxels();
            assert!(
                ext.iter()
                    .all(|&(lo, hi)| lo >= 0 && hi <= slot.max(h.into()))
            );
        }
    }
}

#[test]
fn the_turns_of_a_wall_are_the_edges_of_a_slab_and_those_of_a_pillar_its_corners() {
    let slab = piece("floor_slab");
    let slot = slab.slot_voxels();
    let edges: Vec<_> = (0..4).map(|r| extent(&cells(&piece("wall"), r))).collect();
    let (full, height) = ((0, slot), (0, 20));
    assert_eq!(edges[0], [full, height, (0, 3)]);
    assert_eq!(edges[1], [(slot - 3, slot), height, full]);
    assert_eq!(edges[2], [full, height, (slot - 3, slot)]);
    assert_eq!(edges[3], [(0, 3), height, full]);
    let pillar = piece("pillar");
    assert_eq!(pillar.slot_voxels(), 5);
    let corners: BTreeSet<_> = (0..4)
        .map(|r| extent(&cells(&pillar, r)))
        .map(|e| (e[0].0, e[2].0))
        .collect();
    assert_eq!(corners, BTreeSet::from([(0, 0), (0, 2), (2, 0), (2, 2)]));
}

#[test]
fn the_openings_are_clear_and_framed() {
    let clear = |c: &Cells, xs: std::ops::Range<i32>, ys: std::ops::Range<i32>| {
        ys.flat_map(|y| xs.clone().map(move |x| (x, y)))
            .all(|(x, y)| (0..3).all(|z| !c.contains(&[x, y, z])))
    };
    let door = cells(&piece("doorway"), 0);
    assert!(clear(&door, 5..15, 0..18), "1.0 x 1.8 m to walk through");
    assert_eq!(door.len(), (20 * 20 - 10 * 18) * 3);
    let window = cells(&piece("window_wall"), 0);
    assert!(clear(&window, 5..15, 9..17));
    assert_eq!(window.len(), (20 * 20 - 10 * 8) * 3);
    assert!((0..20).all(|x| window.contains(&[x, 8, 1]) && window.contains(&[x, 17, 1])));
}

#[test]
fn the_stairs_climb_evenly_in_steps_a_body_takes() {
    let stairs = cells(&piece("stairs"), 0);
    let top = |z: i32| {
        let tops: BTreeSet<_> = (0..12)
            .map(|x| (0..20).rev().find(|&y| stairs.contains(&[x, y, z])))
            .collect();
        assert_eq!(tops.len(), 1, "a tread is level");
        tops.first().copied().flatten().expect("a tread") + 1
    };
    let tops: Vec<i32> = (0..20).map(top).collect();
    assert_eq!((tops[0], tops[19]), (2, 20));
    assert!(tops.windows(2).all(|w| (0..=3).contains(&(w[1] - w[0]))));
}

#[test]
fn the_roof_rises_at_45_degrees_and_is_hollow_below() {
    let def = piece("roof_slope");
    let roof = cells(&def, 0);
    for z in 0..20 {
        let ys: Vec<i32> = (0..20).filter(|&y| roof.contains(&[7, y, z])).collect();
        assert_eq!(ys.first(), Some(&z));
        assert!(ys.len() <= 3, "{ys:?}");
    }
    // Two of them, turned to face each other, meet at the ridge.
    let other = cells(&def, 2);
    assert!(roof.contains(&[7, 19, 19]) && other.contains(&[7, 19, 0]));
}

#[test]
fn a_pack_brings_its_own_pieces() {
    let dir = std::env::temp_dir().join(format!("cw_pieces_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let text = r#"(pieces: [(name: "beam", display_name: "Beam", size_voxels: (30, 3, 3),
        snap_voxels: 10, shape: Box)])"#;
    std::fs::write(dir.join("building_pieces.ron"), text).expect("write");
    let pack = DataPack::open(Some(&dir)).expect("pack");
    let reg = BuildingPieceRegistry::load_file(&pack.resolve("building_pieces.ron"));
    let reg = reg.expect("pieces");
    assert_eq!((reg.len(), reg.is_empty()), (1, false));
    assert_eq!(reg.get(0).expect("beam").slot_voxels(), 30);
    std::fs::remove_dir_all(&dir).expect("clean up");
}

#[test]
fn bad_pieces_are_refused_by_name() {
    let good = piece("wall");
    let error = |change: &dyn Fn(&mut BuildingPieceDef)| {
        let mut def = good.clone();
        change(&mut def);
        let text = format!("(pieces: [{}])", ron::to_string(&def).expect("text"));
        let e = BuildingPieceRegistry::parse(&text, Path::new("test.ron")).expect_err("refused");
        e.to_string()
    };
    assert!(error(&|d| d.name = "Big Wall".into()).contains("snake_case"));
    assert!(error(&|d| d.display_name = " ".into()).contains("display_name"));
    assert!(error(&|d| d.size_voxels.1 = 0).contains("size_voxels.1"));
    assert!(error(&|d| d.size_voxels.0 = 33).contains("size_voxels.0"));
    assert!(error(&|d| d.snap_voxels = 0).contains("snap_voxels"));
    let opening = |min_voxels, size_voxels| PieceShape::Opening {
        min_voxels,
        size_voxels,
    };
    assert!(error(&|d| d.shape = opening((12, 0), (10, 4))).contains("opening"));
    assert!(error(&|d| d.shape = opening((0, 0), (20, 20))).contains("nothing"));
    let stairs = |steps, thickness_voxels| PieceShape::Stairs {
        steps,
        thickness_voxels,
    };
    let flight = |d: &mut BuildingPieceDef, shape| {
        d.size_voxels = (12, 20, 20);
        d.shape = shape;
    };
    assert!(error(&|d| flight(d, stairs(7, 5))).contains("steps"));
    assert!(error(&|d| flight(d, stairs(10, 2))).contains("thickness_voxels"));
    let slope = |thickness_voxels| PieceShape::Slope { thickness_voxels };
    assert!(error(&|d| d.shape = slope(3)).contains("45 degrees"));
    assert!(error(&|d| flight(d, slope(1))).contains("thickness_voxels"));
    let twice = ron::to_string(&good).expect("text");
    let twice = format!("(pieces: [{twice}, {twice}])");
    let e = BuildingPieceRegistry::parse(&twice, Path::new("t")).expect_err("twice");
    assert!(e.to_string().contains("twice"));
    assert!(BuildingPieceRegistry::parse("(pieces: [])", Path::new("t")).is_err());
}

/// The mass of a piece stamped in the stone of `density_kg_m3`, kg.
fn mass_kg(def: &BuildingPieceDef, density_kg_m3: f32) -> f64 {
    let voxel_m3 = f64::from(cw_core::consts::VOXEL_SIZE_M).powi(3);
    cells(def, 0).len() as f64 * voxel_m3 * f64::from(density_kg_m3)
}

#[test]
fn the_thin_pieces_cost_a_fraction_of_the_stone_of_a_wall() {
    let materials = cw_data::MaterialRegistry::load_bundled().expect("materials");
    let stone = materials
        .id_of("limestone")
        .and_then(|id| materials.get(id))
        .expect("a stone to price the pieces in");
    let mass = |name: &str| mass_kg(&piece(name), stone.density_kg_m3);
    let voxels = |name: &str| cells(&piece(name), 0).len();
    // One voxel thick against three: a wall of the same face for a third of its voxels.
    let thin = piece("thin_wall");
    assert_eq!(thin.size_voxels, (20, 20, 1));
    assert_eq!(voxels("thin_wall") * 3, voxels("wall"));
    assert!((mass("thin_wall") - mass("wall") / 3.0).abs() < 1.0e-6);
    assert!(mass("thin_wall") < 0.5 * mass("window_wall"));
    // The barricade stands 1.0 m high and halves that again.
    let barricade = piece("barricade");
    assert_eq!(barricade.size_voxels, (20, 10, 1));
    assert_eq!(extent(&cells(&barricade, 0))[1], (0, 10));
    assert_eq!(voxels("barricade") * 2, voxels("thin_wall"));
    assert!((mass("barricade") - 0.5 * mass("thin_wall")).abs() < 1.0e-6);
    assert!(
        (mass("barricade") - 520.0).abs() < 1.0e-2,
        "{} kg",
        mass("barricade")
    );
    // A floor as thin as the wall, of the same footprint as the slab.
    assert_eq!(piece("thin_floor").size_voxels, (20, 1, 20));
    assert_eq!(voxels("thin_floor") * 2, voxels("floor_slab"));
    // All three are one solid body in every turn, like the rest.
    for name in ["thin_wall", "barricade", "thin_floor"] {
        let def = piece(name);
        for rot in 0..4 {
            let set = cells(&def, rot);
            assert_eq!(connected(&set), set.len(), "{name} {rot}");
        }
    }
}
