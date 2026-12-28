//! Sharp meshing of architecture: greedy quads for the voxels that were laid, not grown
//! ([`cw_voxel::PLACED_STATE_BIT`]: what a player builds, and the ruins of the world generator).
//!
//! The mesher (`mesher.rs`) splits the sampled window into natural ground, which stays a smooth
//! dual-grid surface, and architectural cells ([`ArchCells`]). This module turns the latter into
//! axis-aligned rectangles on the voxel faces, in the same [`Vertex`] format, so they share every
//! pipeline with the ground.
//!
//! **Faces.** A cell shows a face towards every neighbour that is not architectural, also towards
//! natural ground: the smooth ground sinks and rises by a fraction of a voxel at a foundation, and
//! the face behind it closes any gap. Only faces with two layers of solid cells in front are left
//! out. Equal faces of a plane are merged into rectangles; a face whose corner occlusion changes
//! along an edge is not merged along that edge, so creases stay dark over one cell.
//!
//! **Where ground meets a wall** the outermost architectural cells take over the density of the
//! ground beside them ([`ArchCells::extend_ground`]), so the smooth surface runs on level into the
//! wall and ends inside it. What of it lies hidden in the building is dropped ([`keep_quad`]).
//!
//! **Levels of detail.** A cell of `2^lod` voxels is architectural if it is over half full or holds a
//! sheet one voxel thick; a thin part split between two cells goes to the fuller one, so walls do
//! not double in thickness ([`ArchCells::resolve`]).

use crate::mesher::{ChunkMesh, HALO, LOD_COUNT, Vertex, Window, unorm16};
use crate::sky_vis::{SkyProbe, ray_origin};
use cw_core::consts::VOXEL_SIZE_M;
use cw_core::glam::{IVec3, Vec3};

/// Ambient occlusion of a face corner by the number of solid cells around it (of the three that
/// touch the corner in the layer before the face; two sides close it whatever the third is).
const CORNER_AO: [f32; 4] = [1.0, 0.78, 0.6, 0.45];
/// Share of the corner occlusion that remains per level of detail: the crease is as wide as a
/// cell, and an 80 cm band must not be as dark as a 10 cm one.
const CORNER_AO_SHARE: [f32; LOD_COUNT] = [1.0, 0.75, 0.5, 0.35];
/// Largest error of the sky visibility interpolated across a rectangle; one that varies more is
/// split.
const SKY_TOLERANCE: f32 = 0.06;
/// How far every rectangle reaches over its edges in its own plane, in cells (0.3 mm at full
/// resolution). A long edge beside several short ones is rounded differently by the rasteriser
/// and would let single pixels of the background through.
const OVERLAP: f32 = 0.003;
/// Corner occlusion (index into [`CORNER_AO`]) and sky visibility of the caps on a chunk border.
const CAP_AO: u8 = 2;
const CAP_SKY: f32 = 0.5;

/// What one cell of the window holds of architecture.
#[derive(Clone, Copy, Default)]
struct ArchCell {
    /// Architectural voxels.
    count: u16,
    /// First and last occupied voxel along each axis (inside the cell).
    lo: [u8; 3],
    hi: [u8; 3],
    /// Most common material.
    mat: u8,
    /// Whether the cell is meshed as architecture (set by [`ArchCells::resolve`]).
    solid: bool,
}

/// The architectural cells of a sampled window (same layout as its density).
pub(crate) struct ArchCells {
    cells: Vec<ArchCell>,
    /// Occupancy in `[-1, 1]` of ground and architecture together, for the ambient occlusion.
    pub(crate) union: Vec<f32>,
}

/// The architectural voxels of one cell while it is being sampled.
#[derive(Default)]
pub(crate) struct ArchTally {
    count: u16,
    lo: [u8; 3],
    hi: [u8; 3],
    /// Materials and their weights (rare extras are dropped).
    mats: [(u8, u32); 4],
    kinds: usize,
}

impl ArchTally {
    /// Counts the voxel at `d` inside the cell with a weight for the choice of the material.
    pub(crate) fn add(&mut self, d: IVec3, mat: u8, weight: u16) {
        for (a, v) in d.to_array().into_iter().enumerate() {
            let v = v as u8;
            self.lo[a] = if self.count == 0 {
                v
            } else {
                self.lo[a].min(v)
            };
            self.hi[a] = self.hi[a].max(v);
        }
        self.count += 1;
        if let Some(e) = self.mats[..self.kinds].iter_mut().find(|e| e.0 == mat) {
            e.1 += u32::from(weight);
        } else if self.kinds < self.mats.len() {
            self.mats[self.kinds] = (mat, u32::from(weight));
            self.kinds += 1;
        }
    }

    /// Whether no voxel was counted.
    pub(crate) fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The most common material (the lowest index among equals).
    fn material(&self) -> u8 {
        self.mats[..self.kinds]
            .iter()
            .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
            .map_or(0, |e| e.0)
    }
}

impl ArchCells {
    /// No architecture in a window of `len` cells.
    pub(crate) fn new(len: usize) -> Self {
        Self {
            cells: vec![ArchCell::default(); len],
            union: Vec::new(),
        }
    }

    /// Stores what was counted in cell `i`.
    pub(crate) fn set(&mut self, i: usize, t: &ArchTally) {
        self.cells[i] = ArchCell {
            count: t.count,
            lo: t.lo,
            hi: t.hi,
            mat: t.material(),
            solid: false,
        };
    }

    /// Whether cell `i` is meshed as architecture.
    #[inline]
    pub(crate) fn solid(&self, i: usize) -> bool {
        self.cells[i].solid
    }

    /// Decides which cells are architecture and fits the ground density to them: architectural
    /// cells are open to the ground's surface (but see [`Self::extend_ground`]); crumbs of
    /// architecture too small for a cell count as ground where there is some.
    pub(crate) fn resolve(&mut self, density: &mut [f32], g: usize, stride: i32) {
        let volume = (stride * stride * stride) as u32;
        let sheet = (stride * stride) as u32;
        let step = [1, g, g * g];
        let solid: Vec<bool> = (0..self.cells.len())
            .map(|i| {
                let c = &self.cells[i];
                let count = u32::from(c.count);
                if count * 2 > volume {
                    return true;
                }
                if count < sheet {
                    return false;
                }
                // A part at most half a cell thick that goes on in the next cell belongs to the
                // fuller of the two (to the lower one if they are equal).
                let at = [i % g, i / g % g, i / (g * g)];
                !(0..3).any(|a| {
                    let (lo, hi) = (i32::from(c.lo[a]), i32::from(c.hi[a]));
                    let (at_lo, at_hi) = (lo == 0, hi == stride - 1);
                    if at_lo == at_hi || (hi - lo + 1) * 2 > stride {
                        return false;
                    }
                    if at_lo {
                        at[a] > 0 && {
                            let o = &self.cells[i - step[a]];
                            o.count >= c.count && i32::from(o.hi[a]) == stride - 1
                        }
                    } else {
                        at[a] + 1 < g && {
                            let o = &self.cells[i + step[a]];
                            o.count > c.count && o.lo[a] == 0
                        }
                    }
                })
            })
            .collect();
        for ((c, d), solid) in self.cells.iter_mut().zip(density.iter_mut()).zip(solid) {
            c.solid = solid;
            if solid {
                *d = -1.0;
            } else if *d > -1.0 {
                *d = (*d + 2.0 * f32::from(c.count) / volume as f32).min(1.0);
            }
        }
        self.union = density.to_vec();
        for (u, c) in self.union.iter_mut().zip(&self.cells) {
            if c.solid {
                *u = 1.0;
            }
        }
    }

    /// Lets the ground run on into the architecture it touches: an architectural cell takes the
    /// lowest density of the ground cells at its four sides, so it is solid exactly where the
    /// ground stands against it. One without ground at its sides takes that of its diagonals (the
    /// corner of a wall) and of the soil lying on it.
    pub(crate) fn extend_ground(&self, density: &mut [f32], g: usize) {
        let gi = |x: usize, y: usize, z: usize| x + g * (y + g * z);
        let mut taken = Vec::new();
        for z in 1..g - 1 {
            for y in 0..g - 1 {
                for x in 1..g - 1 {
                    let i = gi(x, y, z);
                    if !self.solid(i) {
                        continue;
                    }
                    let ground = |i: usize| (!self.solid(i)).then(|| density[i]);
                    let sides = [
                        gi(x - 1, y, z),
                        gi(x + 1, y, z),
                        gi(x, y, z - 1),
                        gi(x, y, z + 1),
                    ];
                    let around = [
                        gi(x - 1, y, z - 1),
                        gi(x + 1, y, z - 1),
                        gi(x - 1, y, z + 1),
                        gi(x + 1, y, z + 1),
                        gi(x, y + 1, z),
                    ];
                    let d = sides
                        .into_iter()
                        .filter_map(ground)
                        .reduce(f32::min)
                        .or_else(|| around.into_iter().filter_map(ground).reduce(f32::max));
                    if let Some(d) = d.filter(|d| *d > -1.0) {
                        taken.push((i, d));
                    }
                }
            }
        }
        for (i, d) in taken {
            density[i] = d;
        }
    }
}

/// Whether the quad of the ground surface between grid cells `inner` (ground side) and `outer`
/// (open side), neighbours along `axis`, is drawn. The surface between two natural cells always
/// is. Inside architecture only the strip along its border remains: the ground that runs on under
/// a wall, and the ground next to it that open air reaches.
pub(crate) fn keep_quad(
    arch: &ArchCells,
    density: &[f32],
    g: usize,
    iso: f32,
    inner: IVec3,
    outer: IVec3,
    axis: usize,
) -> bool {
    let at = |c: IVec3| (c.x + g as i32 * (c.y + g as i32 * c.z)) as usize;
    let (inner_arch, outer_arch) = (arch.solid(at(inner)), arch.solid(at(outer)));
    if !inner_arch && !outer_arch {
        return true;
    }
    if inner_arch && !(axis == 1 && outer.y > inner.y) {
        // The sides and the underside of the building have faces of their own.
        return false;
    }
    let (u, v) = (IVec3::AXES[(axis + 1) % 3], IVec3::AXES[(axis + 2) % 3]);
    [inner, outer].into_iter().any(|c| {
        (0..9).any(|k| {
            let i = at(c + u * (k % 3 - 1) + v * (k / 3 - 1));
            !arch.solid(i) && density[i] < iso
        })
    })
}

/// What two faces must have in common to become one: the material and the occlusion of the
/// corners `(0, 0), (1, 0), (0, 1), (1, 1)` in the plane.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Face {
    mat: u8,
    ao: [u8; 4],
}

impl Face {
    /// Whether the occlusion does not change along the first axis of the plane.
    fn even_u(&self) -> bool {
        self.ao[0] == self.ao[1] && self.ao[2] == self.ao[3]
    }

    /// Whether the occlusion does not change along the second axis of the plane.
    fn even_v(&self) -> bool {
        self.ao[0] == self.ao[2] && self.ao[1] == self.ao[3]
    }
}

/// A rectangle of faces: from `lo` to `hi` (exclusive) in cells of the plane.
#[derive(Clone, Copy)]
struct Rect {
    lo: [i32; 2],
    hi: [i32; 2],
    face: Face,
}

/// Merges the faces of one plane (`n * n`, first axis fastest) into rectangles, taking them out.
fn merge(faces: &mut [Option<Face>], n: i32, mut emit: impl FnMut(Rect)) {
    let at = |u: i32, v: i32| (u + n * v) as usize;
    for v in 0..n {
        for u in 0..n {
            let Some(face) = faces[at(u, v)] else {
                continue;
            };
            let mut u1 = u + 1;
            while face.even_u() && u1 < n && faces[at(u1, v)] == Some(face) {
                u1 += 1;
            }
            let mut v1 = v + 1;
            while face.even_v() && v1 < n && (u..u1).all(|x| faces[at(x, v1)] == Some(face)) {
                v1 += 1;
            }
            for y in v..v1 {
                faces[at(u, y)..at(u, y) + (u1 - u) as usize].fill(None);
            }
            emit(Rect {
                lo: [u, v],
                hi: [u1, v1],
                face,
            });
        }
    }
}

/// One plane of faces of a chunk: at `level` cells along `axis`, facing `sign`.
#[derive(Clone, Copy)]
struct Plane {
    axis: usize,
    sign: i32,
    level: i32,
    /// Voxels per cell.
    stride: i32,
    /// Share of the corner occlusion at this level of detail.
    ao_share: f32,
}

impl Plane {
    /// The two axes of the plane; their cross product is `+axis`.
    fn axes(&self) -> (usize, usize) {
        ((self.axis + 1) % 3, (self.axis + 2) % 3)
    }

    /// Chunk-local cell coordinates of the point `(u, v)` of the plane.
    fn point(&self, [u, v]: [i32; 2]) -> IVec3 {
        let (au, av) = self.axes();
        let mut p = IVec3::ZERO;
        p[self.axis] = self.level;
        p[au] = u;
        p[av] = v;
        p
    }

    fn normal(&self) -> Vec3 {
        let mut n = Vec3::ZERO;
        n[self.axis] = self.sign as f32;
        n
    }

    /// Appends a rectangle with the sky visibility of its corners (in the order of [`Face::ao`]).
    fn push(&self, mesh: &mut ChunkMesh, r: &Rect, sky: [f32; 4]) {
        let (au, av) = self.axes();
        let cell_m = self.stride as f32 * VOXEL_SIZE_M;
        let base = mesh.vertices.len() as u32;
        for (k, sky) in sky.into_iter().enumerate() {
            let (hu, hv) = (k & 1 == 1, k >> 1 == 1);
            let side = |high: bool, a: usize| {
                if high {
                    r.hi[a] as f32 + OVERLAP
                } else {
                    r.lo[a] as f32 - OVERLAP
                }
            };
            let mut pos = Vec3::ZERO;
            pos[self.axis] = self.level as f32;
            pos[au] = side(hu, 0);
            pos[av] = side(hv, 1);
            let ao = CORNER_AO[usize::from(r.face.ao[k])];
            mesh.vertices.push(Vertex {
                pos: (pos * cell_m).to_array(),
                normal: self.normal().to_array(),
                mat_ids: [r.face.mat; 4],
                mat_weights: [255, 0, 0, 0],
                ao: unorm16(1.0 - (1.0 - ao) * self.ao_share),
                sky_vis: unorm16(sky),
            });
        }
        // The diagonal joins the two corners that are closed the least: a single dark corner then
        // stays in its own triangle.
        let ao = r.face.ao;
        let mut quad = if ao[0] + ao[3] <= ao[1] + ao[2] {
            [0, 1, 3, 0, 3, 2]
        } else {
            [1, 3, 2, 1, 2, 0]
        };
        if self.sign < 0 {
            quad.swap(1, 2);
            quad.swap(4, 5);
        }
        mesh.indices.extend(quad.map(|i| base + i));
    }
}

/// The sky visibility at the corners of the cells of one plane, evaluated once each.
struct PlaneSky<'s, 'w> {
    probe: &'s mut SkyProbe<'w>,
    plane: Plane,
    n: i32,
    known: Vec<f32>,
}

impl PlaneSky<'_, '_> {
    fn at(&mut self, uv: [i32; 2]) -> f32 {
        let i = (uv[0] + (self.n + 1) * uv[1]) as usize;
        if self.known[i].is_nan() {
            let normal = self.plane.normal();
            // `ray_origin` counts from the centre of the lowest voxel cell: -0.5 is its corner.
            let (base, frac) = ray_origin(
                self.plane.point(uv),
                Vec3::splat(-0.5),
                normal,
                self.plane.stride,
            );
            self.known[i] = self.probe.sky_vis(base, frac, normal);
        }
        self.known[i]
    }

    fn corners(&mut self, r: &Rect) -> [f32; 4] {
        [
            self.at(r.lo),
            self.at([r.hi[0], r.lo[1]]),
            self.at([r.lo[0], r.hi[1]]),
            self.at(r.hi),
        ]
    }

    /// Whether the values at the corners describe the whole rectangle.
    fn is_even(&mut self, r: &Rect, c: [f32; 4]) -> bool {
        let (w, h) = ((r.hi[0] - r.lo[0]) as f32, (r.hi[1] - r.lo[1]) as f32);
        (r.lo[1]..=r.hi[1]).all(|v| {
            let tv = (v - r.lo[1]) as f32 / h;
            (r.lo[0]..=r.hi[0]).all(|u| {
                let tu = (u - r.lo[0]) as f32 / w;
                let low = c[0] + (c[1] - c[0]) * tu;
                let high = c[2] + (c[3] - c[2]) * tu;
                (self.at([u, v]) - (low + (high - low) * tv)).abs() <= SKY_TOLERANCE
            })
        })
    }

    /// Appends a rectangle, halved until the sky visibility is even across every part.
    fn push(&mut self, mesh: &mut ChunkMesh, r: Rect) {
        let mut todo = vec![r];
        while let Some(r) = todo.pop() {
            let corners = self.corners(&r);
            let size = [r.hi[0] - r.lo[0], r.hi[1] - r.lo[1]];
            if size == [1, 1] || self.is_even(&r, corners) {
                self.plane.push(mesh, &r, corners);
                continue;
            }
            let a = usize::from(size[1] > size[0]);
            let mid = r.lo[a] + size[a] / 2;
            let (mut low, mut high) = (r, r);
            low.hi[a] = mid;
            high.lo[a] = mid;
            todo.push(high);
            todo.push(low);
        }
    }
}

/// Appends the faces of the architectural cells of the chunk; with `caps` also the cut faces of
/// walls that go on in the next chunk, which close the gap to a neighbour of another level of
/// detail like the skirts of the ground do.
pub(crate) fn mesh_arch(
    w: &Window,
    arch: &ArchCells,
    lod: u8,
    sky: &mut SkyProbe<'_>,
    caps: bool,
    mesh: &mut ChunkMesh,
) {
    let (n, g) = (w.n, w.g as i32);
    let grid = |c: IVec3| {
        let p = c + IVec3::splat(HALO);
        (p.x + g * (p.y + g * p.z)) as usize
    };
    let own = |c: IVec3| arch.solid(grid(c));
    let closed = |c: IVec3| arch.union[grid(c)] >= 0.0;
    // The cells of a 3 x 3 square around `c` across `axis`.
    let square = |c: IVec3, axis: usize| {
        let (u, v) = (IVec3::AXES[(axis + 1) % 3], IVec3::AXES[(axis + 2) % 3]);
        (0..9).map(move |k| c + u * (k % 3 - 1) + v * (k / 3 - 1))
    };
    let inside = 0..n;
    if !(inside.clone())
        .any(|z| (inside.clone()).any(|y| (inside.clone()).any(|x| own(IVec3::new(x, y, z)))))
    {
        return;
    }
    let mut faces: Vec<Option<Face>> = vec![None; (n * n) as usize];
    for axis in 0..3 {
        for sign in [1, -1] {
            let out = IVec3::AXES[axis] * sign;
            for layer in 0..n {
                let mut plane = Plane {
                    axis,
                    sign,
                    level: layer,
                    stride: w.stride,
                    ao_share: CORNER_AO_SHARE[usize::from(lod).min(LOD_COUNT - 1)],
                };
                let (au, av) = plane.axes();
                let (eu, ev) = (IVec3::AXES[au], IVec3::AXES[av]);
                let border = layer == if sign > 0 { n - 1 } else { 0 };
                let mut any = [false; 2];
                let mut cap_faces: Vec<Option<Face>> = Vec::new();
                for v in 0..n {
                    for u in 0..n {
                        let c = plane.point([u, v]);
                        let i = grid(c);
                        if !arch.solid(i) {
                            continue;
                        }
                        let (front, mat) = (c + out, arch.cells[i].mat);
                        let slot = (u + n * v) as usize;
                        if own(front) {
                            // A cut through a wall: only near its surface can a gap show it.
                            let near_open = || {
                                [c - out, c, front]
                                    .into_iter()
                                    .any(|c| square(c, axis).any(|c| !closed(c)))
                            };
                            if caps && border && near_open() {
                                cap_faces.resize(faces.len(), None);
                                cap_faces[slot] = Some(Face {
                                    mat,
                                    ao: [CAP_AO; 4],
                                });
                                any[1] = true;
                            }
                            continue;
                        }
                        if closed(front)
                            && square(front, axis).all(closed)
                            && square(front + out, axis).all(closed)
                        {
                            continue;
                        }
                        let corner = |du: i32, dv: i32| {
                            let side = |c| u8::from(closed(c));
                            let (a, b) = (side(front + eu * du), side(front + ev * dv));
                            if a + b == 2 {
                                3
                            } else {
                                a + b + side(front + eu * du + ev * dv)
                            }
                        };
                        faces[slot] = Some(Face {
                            mat,
                            ao: [corner(-1, -1), corner(1, -1), corner(-1, 1), corner(1, 1)],
                        });
                        any[0] = true;
                    }
                }
                plane.level = layer + i32::from(sign > 0);
                if any[0] {
                    let mut plane_sky = PlaneSky {
                        probe: &mut *sky,
                        plane,
                        n,
                        known: vec![f32::NAN; ((n + 1) * (n + 1)) as usize],
                    };
                    merge(&mut faces, n, |r| plane_sky.push(mesh, r));
                }
                if any[1] {
                    merge(&mut cap_faces, n, |r| plane.push(mesh, &r, [CAP_SKY; 4]));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::MesherKind;
    use crate::mesher::{
        ChunkMesh, MAX_LOD, MaterialEntry, MaterialTable, Vertex, mesh_chunk_lod,
        mesh_chunk_lod_no_skirts,
    };
    use crate::uniform_skip::surely_empty;
    use cw_core::coords::{ChunkPos, VoxelPos};
    use cw_core::glam::{IVec3, Vec3};
    use cw_core::ids::MaterialId;
    use cw_voxel::{Voxel, VoxelBounds, VoxelWorld};

    const SOIL: MaterialId = MaterialId(1);
    const STONE: MaterialId = MaterialId(2);
    const CENTRE: ChunkPos = ChunkPos(IVec3::ONE);

    fn table() -> MaterialTable {
        let entry = |solid| MaterialEntry {
            solid,
            color: [0.4; 3],
            roughness: 0.8,
            cover: false,
            liquid: false,
        };
        MaterialTable::new(vec![entry(false), entry(true), entry(true)])
    }

    /// 3^3 loaded chunks of air.
    fn world() -> VoxelWorld {
        let mut w = VoxelWorld::new(VoxelBounds::new(
            VoxelPos::new(0, 0, 0),
            VoxelPos::new(96, 96, 96),
        ));
        for i in 0..27 {
            w.mark_loaded_air(ChunkPos::new(i % 3, i / 3 % 3, i / 9));
        }
        w
    }

    fn fill(w: &mut VoxelWorld, lo: [i32; 3], hi: [i32; 3], v: Voxel) {
        w.fill_box(VoxelPos(lo.into()), VoxelPos(hi.into()), v);
    }

    /// The surface of a chunk without skirts and caps.
    fn mesh(w: &VoxelWorld, pos: ChunkPos, lod: u8) -> ChunkMesh {
        let m = mesh_chunk_lod_no_skirts(w, &table(), pos, MesherKind::SurfaceNets, lod);
        assert!(m.is_valid());
        m
    }

    fn is_sharp(v: &Vertex) -> bool {
        v.normal.iter().filter(|c| c.abs() == 1.0).count() == 1
            && v.normal.iter().filter(|c| **c == 0.0).count() == 2
    }

    /// Triangles as world voxel corners.
    fn triangles(m: &ChunkMesh, pos: ChunkPos) -> Vec<[Vec3; 3]> {
        let o = (pos.0 * 32).as_vec3();
        let at = |i: u32| Vec3::from(m.vertices[i as usize].pos) * 10.0 + o;
        (m.indices.chunks_exact(3))
            .map(|t| [at(t[0]), at(t[1]), at(t[2])])
            .collect()
    }

    /// Whether the ray from `from` along `dir` meets a triangle that faces it, and whether it
    /// meets the back of one first (a look behind the surface).
    fn cast(tris: &[[Vec3; 3]], from: Vec3, dir: Vec3) -> Option<bool> {
        let mut first: Option<(f32, bool)> = None;
        for [a, b, c] in tris {
            let n = (b - a).cross(c - a);
            let slope = n.dot(dir);
            if slope.abs() < 1.0e-9 {
                continue;
            }
            let t = n.dot(a - from) / slope;
            let p = from + dir * t;
            let inside = [(a, b), (b, c), (c, a)]
                .iter()
                .all(|(u, v)| (*v - *u).cross(p - *u).dot(n) >= -1.0e-4 * n.length());
            if t > 0.0 && inside && first.is_none_or(|f| t < f.0) {
                first = Some((t, slope < 0.0));
            }
        }
        first.map(|f| f.1)
    }

    #[test]
    fn a_flat_wall_is_sharp_exact_and_takes_far_fewer_triangles() {
        let (lo, hi) = ([40, 40, 45], [50, 50, 47]);
        let mut laid = world();
        fill(&mut laid, lo, hi, Voxel::placed(STONE));
        let mut grown = world();
        fill(&mut grown, lo, hi, Voxel::from_material(STONE));
        let (wall, blob) = (mesh(&laid, CENTRE, 0), mesh(&grown, CENTRE, 0));
        // The sky may split a side; every vertex lies on the box to a third of a millimetre.
        for v in &wall.vertices {
            assert!(is_sharp(v), "{v:?}");
            let p = Vec3::from(v.pos) * 10.0 + Vec3::splat(32.0);
            let axis = (0..3).find(|&a| v.normal[a] != 0.0).expect("a normal");
            let side = if v.normal[axis] > 0.0 { hi } else { lo }[axis];
            assert!((p[axis] - side as f32).abs() < 1.0e-4, "off the plane: {p}");
            for a in 0..3 {
                assert!(p[a] > lo[a] as f32 - 0.004 && p[a] < hi[a] as f32 + 0.004);
            }
            assert_eq!((v.mat_ids, v.ao), ([STONE.0 as u8; 4], u16::MAX));
        }
        let (n, old) = (wall.triangle_count(), blob.triangle_count());
        assert!((12..=48).contains(&n) && n * 8 < old, "{n} against {old}");
    }

    #[test]
    fn a_building_on_a_hillside_is_sharp_and_the_ground_smooth_without_a_gap() {
        // A slope of 1 in 3 with a hut whose walls (two thick) reach into the ground.
        let slope = || {
            let mut w = world();
            for x in 0..96 {
                let (lo, hi) = ([x, 0, 0], [x + 1, 28 + x / 3, 96]);
                fill(&mut w, lo, hi, Voxel::from_material(SOIL));
            }
            w
        };
        let (bare, mut w) = (slope(), slope());
        fill(&mut w, [40, 38, 40], [56, 56, 56], Voxel::placed(STONE));
        fill(&mut w, [42, 48, 42], [54, 54, 54], Voxel::AIR);
        for lod in 0..=MAX_LOD {
            let m = mesh(&w, CENTRE, lod);
            let (stone, soil): (Vec<_>, Vec<_>) =
                (m.vertices.iter()).partition(|v| v.mat_ids == [STONE.0 as u8; 4]);
            assert!(!stone.is_empty() && !soil.is_empty(), "lod {lod}");
            assert!(stone.iter().copied().all(is_sharp), "lod {lod}");
            assert!(soil.iter().any(|v| !is_sharp(v)), "lod {lod}");
            for v in &m.vertices {
                assert!((Vec3::from(v.normal).length() - 1.0).abs() < 1.0e-3);
            }
        }
        let mut tris = Vec::new();
        for i in 0..27 {
            let pos = ChunkPos::new(i % 3, i / 3 % 3, i / 9);
            tris.extend(triangles(&mesh(&w, pos, 0), pos));
        }
        // Only what lies around the contact matters.
        tris.retain(|t| {
            let c = (t[0] + t[1] + t[2]) / 3.0;
            c.distance(Vec3::new(48.0, 46.0, 48.0)) < 26.0
        });
        // Looking at the foot of every wall from above and from the side never shows the back of
        // a surface.
        let mut seen = 0;
        for k in 0..320 {
            let along = 38.0 + k as f32 * 0.0625 + 0.011;
            for (side, dir) in [
                (Vec3::new(40.0, 0.0, along), Vec3::X),
                (Vec3::new(56.0, 0.0, along), Vec3::NEG_X),
                (Vec3::new(along, 0.0, 40.0), Vec3::Z),
                (Vec3::new(along, 0.0, 56.0), Vec3::NEG_Z),
            ] {
                let ground = 28.0 + (side.x / 3.0).floor();
                for h in -6..14 {
                    let target = side + Vec3::Y * (ground + h as f32 * 0.093);
                    for down in [0.4, 1.2, 4.0] {
                        let d = (dir - Vec3::Y * down).normalize();
                        let hit = cast(&tris, target - d * 7.0, d);
                        assert_ne!(hit, Some(false), "a gap at {target} along {d}");
                        seen += usize::from(hit == Some(true));
                    }
                }
            }
        }
        assert!(seen > 70_000, "{seen} rays met the scene");
        // Away from the hut the ground is the same as without it.
        let far = ChunkPos::new(0, 1, 0);
        assert_eq!(mesh(&w, far, 0), mesh(&bare, far, 0));
    }

    #[test]
    fn chunks_share_a_wall_without_overlap_and_the_same_every_time() {
        let mut w = world();
        fill(&mut w, [0, 0, 0], [96, 38, 96], Voxel::from_material(SOIL));
        fill(&mut w, [20, 30, 40], [80, 60, 44], Voxel::placed(STONE));
        for lod in 0..=MAX_LOD {
            // Front faces of the wall per cell of the plane z = 44: each exactly once.
            let cell = 1 << lod;
            let mut hits = std::collections::BTreeMap::new();
            for i in 0..27 {
                let pos = ChunkPos::new(i % 3, i / 3 % 3, i / 9);
                let m = mesh(&w, pos, lod);
                assert_eq!(m, mesh(&w, pos, lod));
                for t in m.indices.chunks_exact(6) {
                    let v = m.vertices[t[0] as usize];
                    if v.normal != [0.0, 0.0, 1.0] || v.mat_ids != [STONE.0 as u8; 4] {
                        continue;
                    }
                    let at = |i: u32| {
                        Vec3::from(m.vertices[i as usize].pos) * 10.0 + (pos.0 * 32).as_vec3()
                    };
                    let lo = t.iter().map(|&i| at(i)).reduce(Vec3::min).expect("points");
                    let hi = t.iter().map(|&i| at(i)).reduce(Vec3::max).expect("points");
                    let (lo, hi) = (lo.round().as_ivec3(), hi.round().as_ivec3());
                    for y in (lo.y..hi.y).step_by(cell) {
                        for x in (lo.x..hi.x).step_by(cell) {
                            *hits.entry((x, y, lo.z)).or_insert(0) += 1;
                        }
                    }
                }
            }
            assert!(hits.values().all(|&n| n == 1), "lod {lod}: overlap");
            for y in (40..56).step_by(cell) {
                for x in (24..72).step_by(cell) {
                    let n = hits.keys().filter(|k| (k.0, k.1) == (x, y)).count();
                    assert_eq!(n, 1, "lod {lod}: the wall at {x} {y}");
                }
            }
        }
    }

    #[test]
    fn a_crater_opens_sharp_faces_inside_the_wall() {
        let mut w = world();
        fill(&mut w, [36, 36, 44], [60, 60, 50], Voxel::placed(STONE));
        let whole = mesh(&w, CENTRE, 0);
        for p in [[48, 48, 49], [49, 48, 49], [48, 49, 49], [48, 48, 48]] {
            w.set(VoxelPos(p.into()), Voxel::AIR);
        }
        let hit = mesh(&w, CENTRE, 0);
        assert!(hit.vertices.iter().all(is_sharp));
        assert!(hit.triangle_count() > whole.triangle_count());
        // The floor of the crater lies one and two voxels (10 cm each) deep.
        let depth = |z: f32| {
            (hit.vertices.iter())
                .any(|v| v.normal[2] == 1.0 && (v.pos[2] * 10.0 + 32.0 - z).abs() < 1.0e-3)
        };
        assert!(depth(50.0) && depth(49.0) && depth(48.0) && !depth(47.0));
        // Its corners are darker than the open wall.
        assert!(hit.vertices.iter().any(|v| v.ao_f32() < 0.5));
        assert!(whole.vertices.iter().all(|v| v.ao == u16::MAX));
    }

    #[test]
    fn walls_keep_their_thickness_and_stay_visible_at_every_level() {
        for thick in [1, 2, 3, 4, 5] {
            for start in 40..48 {
                let mut w = world();
                fill(
                    &mut w,
                    [32, 32, start],
                    [64, 64, start + thick],
                    Voxel::placed(STONE),
                );
                for lod in 0..=MAX_LOD {
                    let m = mesh(&w, CENTRE, lod);
                    let side = |s: f32| {
                        let mut z: Vec<i32> = (m.vertices.iter())
                            .filter(|v| v.normal[2] == s)
                            .map(|v| (v.pos[2] * 10.0).round() as i32)
                            .collect();
                        z.dedup();
                        z
                    };
                    let (front, back) = (side(1.0), side(-1.0));
                    let what = format!("{thick} thick at {start}, lod {lod}");
                    assert!(front.len() == 1 && back.len() == 1, "{what}");
                    let cell = 1 << lod;
                    let got = front[0] - back[0];
                    assert!(got >= cell && got < thick + cell, "{what}: {got}");
                }
            }
        }
    }

    #[test]
    fn chunks_with_architecture_are_skipped_only_when_nothing_shows() {
        let t = table();
        let full =
            |w: &VoxelWorld, lod| mesh_chunk_lod(w, &t, CENTRE, MesherKind::SurfaceNets, lod);
        // Solid through and through, half of it laid: nothing to see, and nothing is meshed.
        let mut w = world();
        fill(&mut w, [0, 0, 0], [96, 96, 96], Voxel::from_material(SOIL));
        fill(&mut w, [20, 20, 20], [50, 70, 60], Voxel::placed(STONE));
        for lod in 0..=MAX_LOD {
            if surely_empty(&w, &t, CENTRE, lod) {
                assert!(full(&w, lod).is_empty(), "lod {lod}");
            }
        }
        assert!(surely_empty(&w, &t, CENTRE, 0));
        // A chunk of nothing but laid stone in the open is meshed, on every side.
        let mut w = world();
        fill(&mut w, [32, 32, 32], [64, 64, 64], Voxel::placed(STONE));
        for lod in 0..=MAX_LOD {
            assert!(!surely_empty(&w, &t, CENTRE, lod));
            assert!(full(&w, lod).triangle_count() >= 12);
        }
        // So is one that a wall only touches from the next chunk.
        let mut w = world();
        fill(&mut w, [30, 32, 32], [32, 64, 64], Voxel::placed(STONE));
        assert!(!surely_empty(&w, &t, CENTRE, 0));
    }

    #[test]
    fn a_wall_that_goes_on_in_the_next_chunk_is_capped_against_another_level() {
        let mut w = world();
        fill(&mut w, [20, 40, 40], [80, 56, 45], Voxel::placed(STONE));
        let t = table();
        let bare = mesh(&w, CENTRE, 0);
        let full = mesh_chunk_lod(&w, &t, CENTRE, MesherKind::SurfaceNets, 0);
        assert_eq!(
            full.vertices[..bare.vertices.len()].len(),
            bare.vertices.len()
        );
        for (m, caps) in [(&bare, false), (&full, true)] {
            for (sign, x) in [(-1.0, 0.0), (1.0, 3.2)] {
                let any = (m.vertices.iter())
                    .any(|v| v.normal[0] == sign && (v.pos[0] - x).abs() < 1.0e-5);
                assert_eq!(any, caps);
            }
        }
    }
}
