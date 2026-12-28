//! The simulation edit log: which edits change a material and which chunk borders they touch.
#![allow(clippy::expect_used)]

use cw_core::coords::{BrickPos, ChunkPos, VoxelPos};
use cw_core::glam::IVec3;
use cw_core::ids::MaterialId;
use cw_voxel::{Brick, Voxel, VoxelBounds, VoxelWorld};

fn vox(m: u16) -> Voxel {
    Voxel::from_material(MaterialId(m))
}

fn world() -> VoxelWorld {
    VoxelWorld::new(VoxelBounds::new(
        VoxelPos::new(-100, -100, -100),
        VoxelPos::new(100, 100, 100),
    ))
}

#[test]
fn aux_only_edits_are_not_material_changes_and_interior_edits_reach_no_neighbour() {
    let mut w = world();
    w.set(VoxelPos::new(16, 16, 16), vox(3));
    let _ = w.take_edit_log();

    w.set(VoxelPos::new(16, 16, 16), vox(3).with_aux(9));
    let log = w.take_edit_log();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].0, ChunkPos::new(0, 0, 0));
    assert!(log[0].1.material_changed.is_none());
    assert_eq!(log[0].1.changed.neighbour_offsets(12), vec![IVec3::ZERO]);
}

#[test]
fn material_change_at_a_border_reaches_only_the_neighbour_across_it() {
    let mut w = world();
    w.set(VoxelPos::new(31, 5, 5), vox(4));
    let log = w.take_edit_log();
    let m = log[0].1.material_changed.expect("material changed");
    assert_eq!(m.neighbour_offsets(1), vec![IVec3::ZERO, IVec3::X]);
    assert_eq!(m.neighbour_offsets(32).len(), 27);
}

#[test]
fn brick_write_changing_only_aux_is_not_a_material_change() {
    let mut w = world();
    let mut b = Brick::uniform(vox(4));
    w.set_brick(BrickPos::new(0, 0, 0), b.clone());
    let _ = w.take_edit_log();
    b.set_index(0, vox(4).with_aux(1));
    w.set_brick(BrickPos::new(0, 0, 0), b);
    let log = w.take_edit_log();
    assert_eq!(log.len(), 1);
    assert!(log[0].1.material_changed.is_none());
}

#[test]
fn scattered_edits_keep_their_columns_apart_and_wake_only_the_borders_they_touch() {
    let mut w = world();
    // Two opposite corners: the box covers the chunk, the columns do not.
    w.set(VoxelPos::new(1, 5, 1), vox(4));
    w.set(VoxelPos::new(30, 5, 30), vox(4));
    let e = w.take_edit_log()[0].1;
    assert_eq!(e.material_columns.count(), 2);
    assert!(e.material_columns.contains(1, 1) && e.material_columns.contains(30, 30));
    assert!(e.opened_columns.is_empty(), "filled, not opened");
    let boxed = e.material_changed.expect("material").neighbour_offsets(2);
    assert_eq!(boxed.len(), 9);
    let exact = e.material_neighbour_offsets(2);
    assert_eq!(exact.len(), 7);
    for corner in [IVec3::new(1, 0, -1), IVec3::new(-1, 0, 1)] {
        assert!(boxed.contains(&corner) && !exact.contains(&corner));
    }
    assert_eq!(e.material_neighbour_offsets(0), vec![IVec3::ZERO]);
    assert_eq!(e.material_neighbour_offsets(32).len(), 27);
}

#[test]
fn columns_opened_to_air_are_told_apart_by_every_edit_call() {
    let opened = |w: &mut VoxelWorld| {
        let e = w.take_edit_log()[0].1;
        (e.material_columns.count(), e.opened_columns.count())
    };
    let mut w = world();
    w.fill_box(VoxelPos::new(0, 0, 0), VoxelPos::new(16, 8, 16), vox(4));
    assert_eq!(opened(&mut w), (256, 0));
    w.set(VoxelPos::new(3, 7, 3), Voxel::AIR);
    assert_eq!(opened(&mut w), (1, 1));
    w.set(VoxelPos::new(4, 7, 3), vox(5));
    assert_eq!(opened(&mut w), (1, 0));
    w.fill_box(VoxelPos::new(8, 0, 8), VoxelPos::new(10, 8, 11), Voxel::AIR);
    assert_eq!(opened(&mut w), (6, 6));
    let mut b = Brick::uniform(vox(4));
    b.set_index(0, vox(5));
    b.set_index(1, Voxel::AIR);
    w.set(VoxelPos::new(3, 7, 3), vox(4));
    w.set(VoxelPos::new(4, 7, 3), vox(4));
    let _ = w.take_edit_log();
    w.set_brick(BrickPos::new(0, 0, 0), b);
    assert_eq!(opened(&mut w), (2, 1));
}

#[test]
fn replaced_chunks_are_reported_once_and_edits_are_not_replacements() {
    let mut w = world();
    let at = ChunkPos::new(1, 0, -1);
    w.set(VoxelPos::new(40, 5, -5), vox(4));
    assert!(w.take_replaced_chunks().is_empty());
    let chunk = w.remove_chunk(at).expect("loaded");
    assert_eq!(w.take_replaced_chunks(), vec![at]);
    assert!(w.take_replaced_chunks().is_empty());
    w.insert_chunk(at, chunk);
    assert_eq!(w.take_replaced_chunks(), vec![at]);
}
