//! Real roads (`roads.ron`): the OSM polylines stamped into the terrain as weathered roadbeds.
//!
//! The segments of every road polyline are indexed in a grid of [`ROAD_GRID_M`] cells when the
//! generator is built. A chunk (3.2 m across) is therefore looked up in at most two cells per axis
//! and only the segments that can reach it are tested: the work per chunk is O(columns), whatever
//! the size of the road file. Everything is a pure read of immutable state, so chunk order and
//! thread count cannot change a voxel, and neighbouring chunks agree on their shared border.
//!
//! A column whose centre lies within `width_m / 2` of a centreline gets its top one or two surface
//! voxels replaced by the road material, provided the ground is dry and no ruin stands there. The
//! outer fifth of the width gives way to the shoulder material in organic clumps (gravel and grass
//! drifting over the verge): the bed of a road two centuries after it was built. Trees and boulders
//! keep clear of the corridor (see `chunk::trees` and `chunk::props`).
//!
//! A world without `roads.ron` builds an empty [`Roads`] and every test of it short-circuits, so
//! the procedural terrain stays bit-identical.

use crate::error::WorldgenError;
use crate::noise::{Fractal, simplex, stream};
use crate::structures::StructureSite;
use cw_core::consts::{CHUNK_SIZE, VOXEL_SIZE_M};
use cw_core::coords::ChunkPos;
use cw_core::rng::derive_seed;
use cw_data::{MaterialRegistry, ROAD_GRID_M, RoadRegistry};
use cw_voxel::Voxel;
use fastnoise_lite::FastNoiseLite;
use std::collections::HashMap;
use std::sync::Arc;

/// Stream tag of the hash that wears the road edges.
const WEAR_TAG: u64 = 0x726F_6164_0001;
/// Edge of the index grid in voxels.
const CELL_VOXELS: i32 = (ROAD_GRID_M / VOXEL_SIZE_M + 0.5) as i32;
/// Share of the half width, measured out from the centre, that is always roadbed.
const ROAD_EDGE: f32 = 0.8;
/// Voxels of roadbed in the middle of a road (the surface voxel included).
const BED_VOXELS: i32 = 2;
/// Free space kept between a corridor and the trunk axis of a tree, m (beyond the crown radius).
pub(crate) const TREE_CLEARANCE_M: f32 = 0.8;
/// Free space kept between a corridor and a boulder, m (beyond the boulder's radius).
pub(crate) const PROP_CLEARANCE_M: f32 = 0.5;

/// Maps a hash to `[0, 1)`.
fn unit(h: u64) -> f32 {
    ((h >> 11) as f64 / (1u64 << 53) as f64) as f32
}

/// Voxel index to the metre position of its centre.
fn centre_m(i: i32) -> f32 {
    (i as f32 + 0.5) * VOXEL_SIZE_M
}

/// The generated ground of one chunk column, as the road stamping sees it.
#[derive(Clone, Copy)]
pub(crate) struct RoadColumn {
    /// Highest solid voxel row of the ground (global index).
    pub top_j: i32,
    /// Highest row of a plant standing on that ground (at or below [`Self::top_j`] for none).
    pub cover_top_j: i32,
    /// Whether water stands on the column.
    pub wet: bool,
}

/// One straight run of a road polyline: what it stamps, and how far a point is from it.
struct Segment {
    /// Material of the roadbed.
    bed: Voxel,
    /// Material the worn edge gives way to.
    shoulder: Voxel,
    /// Half width of the roadbed, m.
    half_width_m: f32,
    /// Start of the run, m.
    from: (f32, f32),
    /// Offset from the start to the end, m.
    span: (f32, f32),
    /// `1 / (span . span)`, m^-2 (a run of no length is dropped).
    inv_span2: f32,
    /// Bounding box of the corridor, m.
    min_m: (f32, f32),
    /// Bounding box of the corridor, m.
    max_m: (f32, f32),
}

impl Segment {
    /// Distance from the centreline of the run to a point, m.
    fn offset_m(&self, x_m: f32, z_m: f32) -> f32 {
        let (dx, dz) = (x_m - self.from.0, z_m - self.from.1);
        let t = ((dx * self.span.0 + dz * self.span.1) * self.inv_span2).clamp(0.0, 1.0);
        (dx - t * self.span.0).hypot(dz - t * self.span.1)
    }

    /// Whether the corridor (the roadbed plus what the shoulder blends into) may reach the
    /// rectangle `min_m ..= max_m`.
    fn reaches(&self, min_m: (f32, f32), max_m: (f32, f32)) -> bool {
        self.max_m.0 >= min_m.0
            && self.min_m.0 <= max_m.0
            && self.max_m.1 >= min_m.1
            && self.min_m.1 <= max_m.1
    }
}

/// Index cells that a rectangle in metres touches, as `((x0, z0), (x1, z1))` inclusive.
fn cell_bounds(min_m: (f32, f32), max_m: (f32, f32)) -> ((i32, i32), (i32, i32)) {
    let cell = |m: f32| ((m / VOXEL_SIZE_M).floor() as i32).div_euclid(CELL_VOXELS);
    (
        (cell(min_m.0), cell(min_m.1)),
        (cell(max_m.0), cell(max_m.1)),
    )
}

/// The road segments of a world, indexed by the cells they reach.
pub(crate) struct Roads {
    seed: u64,
    segments: Vec<Segment>,
    /// Positions in [`Self::segments`] by index cell, ascending. Only looked up, never iterated.
    by_cell: HashMap<(i32, i32), Vec<u32>>,
    wear: FastNoiseLite,
}

impl Roads {
    /// Resolves the roads of `data` and indexes their segments; an empty registry builds nothing.
    pub(crate) fn new(
        seed: u64,
        data: &RoadRegistry,
        registry: &MaterialRegistry,
    ) -> Result<Self, WorldgenError> {
        let resolved = data.resolve(registry)?;
        let mut segments: Vec<Segment> = Vec::new();
        for road in &resolved {
            let bed = Voxel::placed(road.material);
            let shoulder = Voxel::placed(road.shoulder);
            let half_width_m = road.road.half_width_m();
            for pair in road.road.points_m.windows(2) {
                let from = pair[0];
                let span = (pair[1].0 - from.0, pair[1].1 - from.1);
                let len2 = span.0 * span.0 + span.1 * span.1;
                if len2 <= 0.0 {
                    continue;
                }
                segments.push(Segment {
                    bed,
                    shoulder,
                    half_width_m,
                    from,
                    span,
                    inv_span2: 1.0 / len2,
                    min_m: (
                        from.0.min(pair[1].0) - half_width_m,
                        from.1.min(pair[1].1) - half_width_m,
                    ),
                    max_m: (
                        from.0.max(pair[1].0) + half_width_m,
                        from.1.max(pair[1].1) + half_width_m,
                    ),
                });
            }
        }
        let mut by_cell: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for (i, s) in segments.iter().enumerate() {
            let (lo, hi) = cell_bounds(s.min_m, s.max_m);
            for cz in lo.1..=hi.1 {
                for cx in lo.0..=hi.0 {
                    by_cell.entry((cx, cz)).or_default().push(i as u32);
                }
            }
        }
        if !segments.is_empty() {
            tracing::info!(
                roads = resolved.len(),
                segments = segments.len(),
                cells = by_cell.len(),
                length_m = data.total_length_m(),
                "real roads index"
            );
        }
        Ok(Self {
            seed,
            segments,
            by_cell,
            wear: simplex(seed, stream::ROAD_WEAR, 0.35, Fractal::None, 1),
        })
    }

    /// Whether the world has no roads at all.
    pub(crate) fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    /// Number of indexed segments (exposed for tests).
    pub(crate) fn len(&self) -> usize {
        self.segments.len()
    }

    /// Whether a corridor (its roadbed or the verge it wears into) lies within `radius_m` of a
    /// point. False for every point of a world without roads.
    pub(crate) fn near(&self, x_m: f32, z_m: f32, radius_m: f32) -> bool {
        if self.segments.is_empty() {
            return false;
        }
        let reach = radius_m.max(0.0);
        let (lo, hi) = cell_bounds((x_m - reach, z_m - reach), (x_m + reach, z_m + reach));
        let mut hit = false;
        for cz in lo.1..=hi.1 {
            for cx in lo.0..=hi.0 {
                let Some(indices) = self.by_cell.get(&(cx, cz)) else {
                    continue;
                };
                hit |= indices.iter().any(|&i| {
                    let s = &self.segments[i as usize];
                    s.offset_m(x_m, z_m) <= reach + s.half_width_m
                });
            }
        }
        hit
    }

    /// Whether the roadbed gives way to its shoulder material at a column `edge` (0 at the centre
    /// up to 1 at the rim of the half width) of the column `(x, z)`: organic clumps of gravel and
    /// grass drift over the verge, so a road is never a clean ribbon.
    fn worn(&self, edge: f32, x: i32, z: i32) -> bool {
        let t = (edge - ROAD_EDGE) / (1.0 - ROAD_EDGE);
        let clump = 0.5 + 0.5 * self.wear.get_noise_2d(centre_m(x), centre_m(z));
        let grain = unit(derive_seed(self.seed, &[WEAR_TAG, x as u64, z as u64]));
        t * (0.7 + 0.8 * clump) + 0.2 * (grain - 0.5) > 0.55
    }

    /// The corridor of chunk `(cx, cz)`: the segments that may reach any of its columns.
    pub(crate) fn corridor_of_chunk(&self, cx: i32, cz: i32) -> Corridor<'_> {
        let mut indices: Vec<u32> = Vec::new();
        if !self.segments.is_empty() {
            let chunk_m = CHUNK_SIZE as f32 * VOXEL_SIZE_M;
            let min_m = (cx as f32 * chunk_m, cz as f32 * chunk_m);
            let max_m = (min_m.0 + chunk_m, min_m.1 + chunk_m);
            let (lo, hi) = cell_bounds(min_m, max_m);
            for cz in lo.1..=hi.1 {
                for cx in lo.0..=hi.0 {
                    if let Some(cell) = self.by_cell.get(&(cx, cz)) {
                        indices.extend_from_slice(cell);
                    }
                }
            }
            // A segment that spans several cells was added once per cell.
            indices.sort_unstable();
            indices.dedup();
        }
        Corridor {
            roads: self,
            indices,
        }
    }
}

/// The road segments that may reach one chunk, ascending by position in [`Roads::segments`].
pub(crate) struct Corridor<'a> {
    roads: &'a Roads,
    indices: Vec<u32>,
}

impl Corridor<'_> {
    /// The nearest corridor to a point among `indices`: the distance from its centreline in m and
    /// the position of the segment. Ties go to the first segment of the file, so the answer is
    /// deterministic.
    fn nearest_in(&self, indices: &[u32], x_m: f32, z_m: f32) -> Option<(f32, usize)> {
        let mut best: Option<(f32, usize)> = None;
        for &i in indices {
            let s = &self.roads.segments[i as usize];
            let d = s.offset_m(x_m, z_m);
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, i as usize));
            }
        }
        best
    }

    /// [`Self::nearest_in`] over every segment that may reach the chunk.
    #[cfg(test)]
    fn nearest(&self, x_m: f32, z_m: f32) -> Option<(f32, usize)> {
        self.nearest_in(&self.indices, x_m, z_m)
    }

    /// Stamps the roadbeds of this corridor into chunk `pos`, laid out `[z][x][y]`. `column`
    /// gives the generated ground of the chunk's columns, indexed `z * CHUNK_SIZE + x`; `sites`
    /// are the ruins of the chunk, whose footprints keep their own surface.
    pub(crate) fn stamp(
        &self,
        pos: ChunkPos,
        sites: &[Arc<StructureSite>],
        buf: &mut [Voxel],
        column: impl Fn(usize) -> RoadColumn,
    ) {
        if self.indices.is_empty() {
            return;
        }
        let cs = CHUNK_SIZE;
        let origin = pos.0 * cs;
        let base_j = origin.y;
        let chunk_m = cs as f32 * VOXEL_SIZE_M;
        let (x0, z0) = (
            origin.x as f32 * VOXEL_SIZE_M,
            origin.z as f32 * VOXEL_SIZE_M,
        );
        let relevant: Vec<u32> = (self.indices.iter().copied())
            .filter(|&i| {
                self.roads.segments[i as usize].reaches((x0, z0), (x0 + chunk_m, z0 + chunk_m))
            })
            .collect();
        if relevant.is_empty() {
            return;
        }
        for (c, out) in buf.chunks_exact_mut(cs as usize).enumerate() {
            let (x, z) = (origin.x + c as i32 % cs, origin.z + c as i32 / cs);
            let (xm, zm) = (centre_m(x), centre_m(z));
            let Some((offset_m, index)) = self.nearest_in(&relevant, xm, zm) else {
                continue;
            };
            let segment = &self.roads.segments[index];
            if offset_m > segment.half_width_m {
                continue;
            }
            let ground = column(c);
            // The bed is the surface row and the rows under it. A chunk that holds any of them
            // stamps its share, so the bed stays two voxels thick across a chunk border too.
            let (top, bottom) = (ground.top_j, ground.top_j - BED_VOXELS + 1);
            if ground.wet || bottom >= base_j + cs || top < base_j {
                continue;
            }
            if sites.iter().any(|s| s.contains_xz(x, z)) {
                continue;
            }
            let edge = (offset_m / segment.half_width_m).clamp(0.0, 1.0);
            let worn = edge > ROAD_EDGE && self.roads.worn(edge, x, z);
            let (material, depth) = if worn {
                (segment.shoulder, 1)
            } else {
                (segment.bed, BED_VOXELS)
            };
            let surface = ground.top_j;
            // The plant that stood on the surface gives way to the bed.
            for j in surface + 1..=ground.cover_top_j {
                write_row(out, base_j, j, Voxel::AIR);
            }
            for k in 0..depth {
                write_row(out, base_j, surface - k, material);
            }
        }
    }
}

/// Writes global row `j` of one chunk column sliced as `out` (`base_j` first), if it is inside.
fn write_row(out: &mut [Voxel], base_j: i32, j: i32, v: Voxel) {
    if let Some(slot) = usize::try_from(j - base_j)
        .ok()
        .and_then(|ly| out.get_mut(ly))
    {
        *slot = v;
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use cw_data::{RoadDef, RoadKind};

    fn registry() -> MaterialRegistry {
        MaterialRegistry::load_bundled().expect("materials")
    }

    /// A straight road along x from `(10, 20)` to `(60, 20)`, 4.5 m wide.
    fn straight(width_m: f32) -> RoadRegistry {
        RoadRegistry {
            roads: vec![RoadDef {
                kind: RoadKind::Paved,
                width_m,
                material: "gravel".into(),
                shoulder_material: "topsoil".into(),
                points_m: vec![(10.0, 20.0), (60.0, 20.0)],
            }],
        }
    }

    fn roads(width_m: f32) -> Roads {
        Roads::new(7, &straight(width_m), &registry()).expect("roads")
    }

    #[test]
    fn an_empty_registry_indexes_nothing() {
        let r = Roads::new(7, &RoadRegistry::default(), &registry()).expect("roads");
        assert!(r.is_empty());
        assert_eq!(r.len(), 0);
        assert!(!r.near(10.0, 20.0, 100.0));
        assert!(r.corridor_of_chunk(0, 0).nearest(10.0, 20.0).is_none());
    }

    #[test]
    fn the_index_finds_a_road_from_any_cell_it_reaches() {
        let r = roads(4.5);
        assert_eq!(r.len(), 1);
        // On the centreline, on the rim, just outside it.
        assert!(r.near(35.0, 20.0, 0.0));
        assert!(r.near(35.0, 22.2, 0.0));
        assert!(!r.near(35.0, 22.4, 0.0));
        // A run ends at its last point: the corridor reaches no further than half a width past it.
        assert!(r.near(8.0, 20.0, 0.0));
        assert!(!r.near(7.0, 20.0, 0.0));
        assert!(r.near(10.5, 20.0, 1.0));
        // Every cell along the road reaches at least one segment.
        for cx in 0..20 {
            assert!(
                r.corridor_of_chunk(cx, 6)
                    .nearest(centre_m(cx * 32), 20.0)
                    .is_some()
            );
        }
    }

    #[test]
    fn a_span_across_cells_is_indexed_once_per_corridor() {
        let r = roads(4.5);
        let corridor = r.corridor_of_chunk(1, 6);
        let mut sorted = corridor.indices.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(corridor.indices, sorted);
    }

    #[test]
    fn worn_edges_appear_towards_the_rim_only() {
        let r = roads(4.5);
        let (mut worn, mut bed) = (0, 0);
        for z in 150..250 {
            for x in 0..200 {
                let edge = (centre_m(z) - 20.0).abs() / 2.25;
                if edge > 1.0 {
                    continue;
                }
                if r.worn(edge, x, z) {
                    assert!(edge > ROAD_EDGE, "worn inside the bed at edge {edge}");
                    worn += 1;
                } else {
                    bed += 1;
                }
            }
        }
        // Part of the rim wears away and part of it keeps the bed: the noise makes clumps.
        assert!(worn > 1000 && bed > 1000, "{worn} worn, {bed} kept");
    }

    #[test]
    fn zero_length_runs_are_dropped() {
        let data = RoadRegistry {
            roads: vec![RoadDef {
                kind: RoadKind::Paved,
                width_m: 4.0,
                material: "gravel".into(),
                shoulder_material: "gravel".into(),
                points_m: vec![(0.0, 0.0), (0.0, 0.0), (10.0, 0.0)],
            }],
        };
        let r = Roads::new(7, &data, &registry()).expect("roads");
        assert_eq!(r.len(), 1);
    }
}
