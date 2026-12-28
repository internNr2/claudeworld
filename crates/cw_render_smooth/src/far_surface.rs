//! Per-ring 2D surface textures of the far clipmap, baked on the CPU whenever the clipmap is
//! rebuilt and sampled per pixel by `fs_far` (see `smooth_terrain.wgsl`).
//!
//! The 4 to 32 m triangles of the clipmap cannot carry a crisp normal or a clean material
//! boundary, so every ring gets two [`SURFACE_SIZE`] squared textures covering the area of the
//! ring (rings 0 to 2: the ring extent around the clipmap centre; the last ring: the whole world):
//!
//! * `normal` (RGBA8): world-space normal x and z (`0.5 + 0.5 n`, y is rebuilt), forest canopy
//!   density and the openness of the land around the texel ([`terrain_openness`]: 0 in a ravine,
//!   0.5 on a plane, 1 on a ridge). The normal comes from the bicubic plan height plus deterministic, slope-weighted erosion detail; in ring 0 from the generator's
//!   own surface where a [`SurfaceSampler`] is given (cliff terraces, see [`crate::far_relief`]),
//!   without the invented erosion detail.
//! * `material` (RGBA8 uint): the two strongest surface materials of the plan cells around the
//!   texel and the weight of the second (0..255), with the lookup position warped by noise so
//!   material borders are organic instead of following the plan grid; then the
//!   erosion gullies ([`gullies`], [`pack_gully`]) for ring 0, whose texels are fine enough
//!   for them (the shader computes those of the outer rings per pixel, from the same function).
//!
//! Two textures of 256 x 256 x 4 rings, 4 bytes a texel: 2 MiB per set. The GPU holds two sets
//! ([`SURFACE_SETS`]): a rebuild is uploaded into the one not drawn and the frame uniform switches
//! to it in the frame the new clipmap tiles are swapped in.

use crate::far_mesh::{RING_EXTENTS_M, RING_STEPS_M};
use crate::far_relief::{SurfaceSampler, TEXEL_TAPS, filtered_surface_m, relief_weight};
use cw_render::FarTerrainData;
use rayon::prelude::*;

/// Edge of every ring texture in texels.
pub const SURFACE_SIZE: usize = 256;
/// Number of rings (one texture layer each).
pub const SURFACE_RINGS: usize = RING_STEPS_M.len();
/// Surface sets on the GPU (double buffered: `SURFACE_SETS * SURFACE_RINGS` layers).
pub const SURFACE_SETS: usize = 2;
/// Canopy height (m) at which the baked canopy density starts and where it saturates. The
/// height counts the cover too: a closed forest of the bundled biomes reaches 5 to 9 m, open
/// woodland stays below 2 m.
const CANOPY_DENSITY_M: (f32, f32) = (1.0, 6.0);
/// Relative strength of the erosion gradient added to the plan gradient (before the slope weight).
const EROSION_GRADIENT: f32 = 0.10;
/// Wavelengths of the two erosion octaves: at least this many metres, and at least this many texels.
const EROSION_MIN_WAVELENGTH_M: f32 = 40.0;
const EROSION_WAVELENGTH_TEXELS: f32 = 5.0;
/// Largest warp of the material lookup, as a fraction of the plan cell.
const MATERIAL_WARP_CELLS: f32 = 0.45;

/// Radii (m) of the two circles [`terrain_openness`] compares a point with: the gully it lies in
/// and the valley around that.
const OPENNESS_RADII_M: [f32; 2] = [28.0, 96.0];
/// Mean rise of a circle over its centre, as a share of its radius, at which the openness
/// saturates.
const OPENNESS_FULL_RISE: [f32; 2] = [0.22, 0.30];
/// Unit offsets of the 8 samples on a circle.
const CIRCLE: [(f32, f32); 8] = {
    const D: f32 = std::f32::consts::FRAC_1_SQRT_2;
    [
        (1.0, 0.0),
        (D, D),
        (0.0, 1.0),
        (-D, D),
        (-1.0, 0.0),
        (-D, -D),
        (0.0, -1.0),
        (D, -D),
    ]
};

/// Distance (m) between neighbouring erosion gullies, the large ones and their side gullies
/// (`GULLY_M` in smooth_terrain.wgsl).
const GULLY_M: [f32; 2] = [60.0, 21.0];
/// Gullies across one lattice cell of their noise (`GULLY_CYCLES` in smooth_terrain.wgsl).
const GULLY_CYCLES: f32 = 1.4;
/// Lattice salts of the two octaves (as in `far_relief` of smooth_terrain.wgsl).
const GULLY_SALTS: [u32; 2] = [0x51, 0xa7];
/// Gully slope the largest stored value stands for (`GULLY_RANGE` in smooth_terrain.wgsl).
const GULLY_RANGE: f32 = 1.2;

/// The baked textures of one ring.
#[derive(Clone, Debug)]
pub struct RingSurface {
    /// World position `(x, z)` of the lower corner of the texture, metres.
    pub origin_m: (f32, f32),
    /// Edge of the (square) texture area in metres.
    pub size_m: f32,
    /// Row-major `[nx, nz, canopy, openness]` bytes (see the module documentation).
    pub normal: Vec<[u8; 4]>,
    /// Row-major `[material a, material b, weight of b, gully]` bytes ([`pack_gully`]).
    pub material: Vec<[u8; 4]>,
}

/// The baked surface of all rings (empty vectors for degenerate data).
#[derive(Clone, Debug, Default)]
pub struct FarSurface {
    /// One entry per ring, finest first (empty when nothing was baked).
    pub rings: Vec<RingSurface>,
}

/// World window `(origin, size)` in metres of ring `ring`'s texture for a clipmap centred at
/// `centre_m` in a world of `world_m`.
pub fn ring_window(ring: usize, centre_m: (f32, f32), world_m: (f32, f32)) -> ((f32, f32), f32) {
    match RING_EXTENTS_M.get(ring) {
        Some(&e) => ((centre_m.0 - e, centre_m.1 - e), 2.0 * e),
        None => ((0.0, 0.0), world_m.0.max(world_m.1)),
    }
}

/// Catmull-Rom weights of the four taps around a sample at fraction `t`.
fn cubic_weights(t: f32) -> [f32; 4] {
    let (t2, t3) = (t * t, t * t * t);
    [
        0.5 * (-t3 + 2.0 * t2 - t),
        0.5 * (3.0 * t3 - 5.0 * t2 + 2.0),
        0.5 * (-3.0 * t3 + 4.0 * t2 + t),
        0.5 * (t3 - t2),
    ]
}

/// Bicubic (Catmull-Rom) plan height at world `(x, z)`, clamped at the map border.
fn bicubic_height(data: &FarTerrainData, x: f32, z: f32) -> f32 {
    let (w, h) = data.cells;
    let u = x / data.cell_m - 0.5;
    let v = z / data.cell_m - 0.5;
    let (i0, j0) = (u.floor(), v.floor());
    let (wu, wv) = (cubic_weights(u - i0), cubic_weights(v - j0));
    let at = |i: i64, j: i64| {
        let (i, j) = (
            i.clamp(0, w as i64 - 1) as usize,
            j.clamp(0, h as i64 - 1) as usize,
        );
        data.height_m[j * w + i]
    };
    let mut sum = 0.0;
    for (dj, wj) in wv.iter().enumerate() {
        let mut row = 0.0;
        for (di, wi) in wu.iter().enumerate() {
            row += wi * at(i0 as i64 + di as i64 - 1, j0 as i64 + dj as i64 - 1);
        }
        sum += wj * row;
    }
    sum
}

/// Hash of a lattice point to `[0, 1)`.
fn lattice(i: i32, j: i32, salt: u32) -> f32 {
    let mut h = (i as u32).wrapping_mul(0x9e37_79b1) ^ (j as u32).wrapping_mul(0x85eb_ca77) ^ salt;
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297a_2d39);
    h ^= h >> 15;
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// Smooth value noise in `[-1, 1]` with lattice spacing `wavelength_m`.
fn value_noise(x: f32, z: f32, wavelength_m: f32, salt: u32) -> f32 {
    let (u, v) = (x / wavelength_m, z / wavelength_m);
    let (iu, iv) = (u.floor(), v.floor());
    let (fu, fv) = (u - iu, v - iv);
    let (su, sv) = (fu * fu * (3.0 - 2.0 * fu), fv * fv * (3.0 - 2.0 * fv));
    let (i, j) = (iu as i32, iv as i32);
    let top = lattice(i, j, salt) * (1.0 - su) + lattice(i + 1, j, salt) * su;
    let bottom = lattice(i, j + 1, salt) * (1.0 - su) + lattice(i + 1, j + 1, salt) * su;
    2.0 * (top * (1.0 - sv) + bottom * sv) - 1.0
}

/// Erosion height detail (metres) at `(x, z)`: two octaves whose amplitude scales with their
/// wavelength so the added gradient is about `EROSION_GRADIENT` whatever the texel size.
fn erosion_height(x: f32, z: f32, texel_m: f32) -> f32 {
    let wa = EROSION_MIN_WAVELENGTH_M.max(EROSION_WAVELENGTH_TEXELS * texel_m);
    let wb = 0.45 * wa;
    EROSION_GRADIENT * (wa * value_noise(x, z, wa, 11) + 0.6 * wb * value_noise(x, z, wb, 23))
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Samples a per-cell map bilinearly (cell centres at half cells, clamped at the border).
fn bilinear_cells(data: &FarTerrainData, map: &[f32], x: f32, z: f32) -> f32 {
    let (w, h) = data.cells;
    let u = (x / data.cell_m - 0.5).clamp(0.0, (w - 1) as f32);
    let v = (z / data.cell_m - 0.5).clamp(0.0, (h - 1) as f32);
    let (i, j) = (
        (u.floor() as usize).min(w - 2),
        (v.floor() as usize).min(h - 2),
    );
    let (fu, fv) = (u - i as f32, v - j as f32);
    let at = |i: usize, j: usize| map[j * w + i];
    let top = at(i, j) * (1.0 - fu) + at(i + 1, j) * fu;
    let bottom = at(i, j + 1) * (1.0 - fu) + at(i + 1, j + 1) * fu;
    top * (1.0 - fv) + bottom * fv
}

/// How open the land lies at world `(x, z)`, in `[0, 1]`: 0 at the bottom of a ravine, 0.5 on any
/// plane however steep, 1 on a sharp ridge. It is the mean height of two circles around the point
/// against its own, so it depends on the position alone and all rings agree on it.
///
/// `data` must hold at least 2 x 2 cells.
pub fn terrain_openness(data: &FarTerrainData, x: f32, z: f32) -> f32 {
    let centre = bilinear_cells(data, &data.height_m, x, z);
    let mut concavity = 0.0;
    for (radius, full) in OPENNESS_RADII_M.into_iter().zip(OPENNESS_FULL_RISE) {
        let mut sum = 0.0;
        for (dx, dz) in CIRCLE {
            sum += bilinear_cells(data, &data.height_m, x + dx * radius, z + dz * radius);
        }
        let rise = (sum / CIRCLE.len() as f32 - centre) / radius;
        concavity += (rise / full).clamp(-1.0, 1.0);
    }
    (0.5 - 0.5 * concavity / OPENNESS_RADII_M.len() as f32).clamp(0.0, 1.0)
}

/// Start of the gully stripes at a lattice corner, `[0, 1)` (`corner_hash` of the shader).
fn gully_start(i: i32, j: i32, salt: u32) -> f32 {
    let mut h = (i as u32).wrapping_mul(0x8da6_b343) ^ (j as u32).wrapping_mul(0xd816_3841) ^ salt;
    h = (h ^ (h >> 16)).wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    (h & 0xffff) as f32 / 65536.0
}

/// One octave of erosion gullies `wave_m` apart, `side` being the horizontal unit vector across
/// the slope: `(slope along side, height -1 floor .. 1 rib)`. Mirrors `gully_octave` of the shader.
fn gully_octave(x: f32, z: f32, side: (f32, f32), wave_m: f32, salt: u32) -> (f32, f32) {
    let cell = wave_m * GULLY_CYCLES;
    let (u, v) = (x / cell, z / cell);
    let (i, j) = (u.floor(), v.floor());
    let (fu, fv) = (u - i, v - j);
    let (su, sv) = (fu * fu * (3.0 - 2.0 * fu), fv * fv * (3.0 - 2.0 * fv));
    let (mut c, mut s) = (0.0f32, 0.0f32);
    for (dj, wj) in [(0, 1.0 - sv), (1, sv)] {
        for (di, wi) in [(0, 1.0 - su), (1, su)] {
            let along = (fu - di as f32) * side.0 + (fv - dj as f32) * side.1;
            let start = gully_start(i as i32 + di, j as i32 + dj, salt);
            let phase = std::f32::consts::TAU * (start + GULLY_CYCLES * along);
            c += wi * wj * phase.cos();
            s += wi * wj * phase.sin();
        }
    }
    let len = (c * c + s * s + 0.06).sqrt();
    let (c, s) = (c / len, s / len);
    (-s / (0.35 + 2.0 * (0.5 - 0.5 * c).max(0.0).sqrt()), c)
}

/// The erosion gullies at world `(x, z)` on ground of height gradient `(gx, gz)`: their slope
/// across the hillside and how deep in one the point lies (0..1). Both fade to 0 on gentle ground.
fn gullies(x: f32, z: f32, gx: f32, gz: f32) -> (f32, f32) {
    let grade = gx.hypot(gz);
    let cut = smoothstep(0.10, 0.55, grade);
    if cut <= 0.0 {
        return (0.0, 0.0);
    }
    // Downhill, and the direction across the slope.
    let down = (-gx / grade, -gz / grade);
    let side = (-down.1, down.0);
    let a = gully_octave(x, z, side, GULLY_M[0], GULLY_SALTS[0]);
    let lean = 0.7 * a.0;
    let (sx, sz) = (side.0 - down.0 * lean, side.1 - down.1 * lean);
    let len = sx.hypot(sz);
    let b = gully_octave(x, z, (sx / len, sz / len), GULLY_M[1], GULLY_SALTS[1]);
    (
        cut * (0.85 * a.0 + 0.65 * b.0),
        cut * (-0.55 * a.1 - 0.35 * b.1).clamp(0.0, 1.0),
    )
}

/// A gully in one byte: its slope over `-GULLY_RANGE..=GULLY_RANGE` in the upper 5 bits (15 is
/// level), its depth in the lower 3. The shader filters both between the texels.
fn pack_gully(slope: f32, floor: f32) -> u8 {
    let s = (15.0 + 15.0 * (slope / GULLY_RANGE).clamp(-1.0, 1.0)).round() as u8;
    let f = (7.0 * floor.clamp(0.0, 1.0)).round() as u8;
    s << 3 | f
}

/// The two strongest materials of the per-cell `map` around `(x, z)` in ascending id order and
/// the weight (0..255) of the second (higher) one. Cells within `radius` cells vote with a tent
/// weight, so material borders (and thin strata that alternate from cell to cell) blend smoothly
/// at the scale of the texel instead of flickering between two ids.
fn top_two_materials(data: &FarTerrainData, map: &[u16], x: f32, z: f32, radius: i64) -> [u8; 4] {
    let (w, h) = data.cells;
    let (ci, cj) = ((x / data.cell_m) as i64, (z / data.cell_m) as i64);
    // Distinct ids and their summed weights (a sorted small list: deterministic order).
    let mut votes: Vec<(u8, f32)> = Vec::with_capacity(8);
    for dj in -radius..=radius {
        for di in -radius..=radius {
            let (i, j) = (
                (ci + di).clamp(0, w as i64 - 1) as usize,
                (cj + dj).clamp(0, h as i64 - 1) as usize,
            );
            let id = u8::try_from(map[j * w + i]).unwrap_or(0);
            let wt = ((radius + 1 - di.abs()) * (radius + 1 - dj.abs())) as f32;
            match votes.binary_search_by_key(&id, |v| v.0) {
                Ok(k) => votes[k].1 += wt,
                Err(k) => votes.insert(k, (id, wt)),
            }
        }
    }
    let mut order: Vec<usize> = (0..votes.len()).collect();
    order.sort_by(|&a, &b| votes[b].1.total_cmp(&votes[a].1).then(a.cmp(&b)));
    let first = order[0];
    let Some(&second) = order.get(1) else {
        return [votes[first].0, votes[first].0, 0, 0];
    };
    // Ascending ids, the weight is the share of the higher one: a material always keeps its slot,
    // so the shader's per-slot hill-scale bias cannot flip between texels.
    let (lo, hi) = if votes[first].0 < votes[second].0 {
        (first, second)
    } else {
        (second, first)
    };
    let share = votes[hi].1 / (votes[hi].1 + votes[lo].1);
    [votes[lo].0, votes[hi].0, quantize(share), 0]
}

/// Where a ring follows the generator surface: the sampler, the clipmap centre and the world size.
#[derive(Clone, Copy)]
struct Relief<'a> {
    sampler: &'a dyn SurfaceSampler,
    centre_m: (f32, f32),
    world_m: (f32, f32),
}

/// Bakes one ring's textures from the per-cell `materials` (`relief` for the ring that carries
/// the generator surface, `gullied` for the one that carries the erosion gullies).
fn bake_ring(
    data: &FarTerrainData,
    origin_m: (f32, f32),
    size_m: f32,
    materials: &[u16],
    relief: Option<Relief<'_>>,
    gullied: bool,
) -> RingSurface {
    let n = SURFACE_SIZE;
    let texel = size_m / n as f32;
    let stride = n + 2;
    let pos = |i: i64, j: i64| {
        (
            origin_m.0 + (i as f32 + 0.5) * texel,
            origin_m.1 + (j as f32 + 0.5) * texel,
        )
    };
    // Heights and erosion detail on the texel grid plus a one texel border for the gradients.
    // Where the generator surface replaces the plan, its erosion detail fades out with it.
    let mut height = vec![0.0f32; stride * stride];
    let mut erosion = vec![0.0f32; stride * stride];
    height
        .par_chunks_mut(stride)
        .zip(erosion.par_chunks_mut(stride))
        .enumerate()
        .for_each(|(row, (h_row, e_row))| {
            for col in 0..stride {
                let (x, z) = pos(col as i64 - 1, row as i64 - 1);
                let plan = bicubic_height(data, x, z);
                let wt = relief.map_or(0.0, |r| relief_weight(r.centre_m, x, z));
                h_row[col] = match relief {
                    Some(r) if wt > 0.0 => {
                        plan + wt
                            * (filtered_surface_m(r.sampler, x, z, texel, TEXEL_TAPS, r.world_m)
                                - plan)
                    }
                    _ => plan,
                };
                e_row[col] = (1.0 - wt) * erosion_height(x, z, texel);
            }
        });
    let mut normal = vec![[0u8; 4]; n * n];
    let mut material = vec![[0u8; 4]; n * n];
    let canopy = &data.canopy_height_m;
    // Votes span about one texel on each side (at least two cells).
    let vote_radius = ((texel / data.cell_m).ceil() as i64).max(2);
    let has_canopy = canopy.len() == data.cells.0 * data.cells.1;

    normal
        .par_chunks_mut(n)
        .zip(material.par_chunks_mut(n))
        .enumerate()
        .for_each(|(j, (n_row, m_row))| {
            for i in 0..n {
                let c = (j + 1) * stride + i + 1;
                let inv = 1.0 / (2.0 * texel);
                let (gx, gz) = (
                    (height[c + 1] - height[c - 1]) * inv,
                    (height[c + stride] - height[c - stride]) * inv,
                );
                let (ex, ez) = (
                    (erosion[c + 1] - erosion[c - 1]) * inv,
                    (erosion[c + stride] - erosion[c - stride]) * inv,
                );
                // Steep ground gullies more, gentle ground keeps a quiet base of micro relief.
                let slope = gx.hypot(gz);
                let gain = 0.5 + 1.5 * smoothstep(0.1, 0.6, slope);
                let nrm = unit_normal_xz(-(gx + gain * ex), -(gz + gain * ez));
                let (x, z) = pos(i as i64, j as i64);
                let density = if has_canopy {
                    smoothstep(
                        CANOPY_DENSITY_M.0,
                        CANOPY_DENSITY_M.1,
                        bilinear_cells(data, canopy, x, z),
                    )
                } else {
                    0.0
                };
                // The gullies follow the plan's slope: the cliff terraces would tear them apart.
                let (gully, floor) = if gullied {
                    let e = data.cell_m;
                    let rise =
                        |dx: f32, dz: f32| bilinear_cells(data, &data.height_m, x + dx, z + dz);
                    let px = (rise(e, 0.0) - rise(-e, 0.0)) / (2.0 * e);
                    let pz = (rise(0.0, e) - rise(0.0, -e)) / (2.0 * e);
                    gullies(x, z, px, pz)
                } else {
                    (0.0, 0.0)
                };
                n_row[i] = [
                    quantize(0.5 + 0.5 * nrm.0),
                    quantize(0.5 + 0.5 * nrm.1),
                    quantize(density),
                    quantize(terrain_openness(data, x, z)),
                ];
                let warp = MATERIAL_WARP_CELLS * data.cell_m;
                let (wx, wz) = (
                    warp * value_noise(x, z, 3.0 * data.cell_m, 51),
                    warp * value_noise(x, z, 3.0 * data.cell_m, 67),
                );
                m_row[i] = top_two_materials(data, materials, x + wx, z + wz, vote_radius);
                m_row[i][3] = pack_gully(gully, floor);
            }
        });
    RingSurface {
        origin_m,
        size_m,
        normal,
        material,
    }
}

/// Unit normal `(x, z)` components of the surface with height gradient `(-nx, -nz)` per unit
/// (y is `sqrt(1 - x^2 - z^2)`).
fn unit_normal_xz(nx: f32, nz: f32) -> (f32, f32) {
    let len = (nx * nx + 1.0 + nz * nz).sqrt();
    (nx / len, nz / len)
}

fn quantize(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Bakes the surface textures of all rings for a clipmap centred at `centre_m` (ring 0 following
/// `surface` where given). Returns no rings when the data is degenerate. Rows are baked in
/// parallel.
pub fn bake_far_surface(
    data: &FarTerrainData,
    centre_m: (f32, f32),
    surface: Option<&dyn SurfaceSampler>,
) -> FarSurface {
    let (w, h) = data.cells;
    if w < 2 || h < 2 || data.height_m.len() != w * h || data.surface_material.len() != w * h {
        return FarSurface::default();
    }
    let world_m = (w as f32 * data.cell_m, h as f32 * data.cell_m);
    FarSurface {
        rings: (0..SURFACE_RINGS)
            .map(|r| {
                let (origin, size) = ring_window(r, centre_m, world_m);
                let relief = surface.filter(|_| r == 0).map(|sampler| Relief {
                    sampler,
                    centre_m,
                    world_m,
                });
                // Ring 0, next to the voxel terrain, shows the ground the voxels show rather than
                // the tree canopies (the instanced trees stand on it there).
                let materials = if r == 0 && data.ground_material.len() == w * h {
                    &data.ground_material
                } else {
                    &data.surface_material
                };
                bake_ring(data, origin, size, materials, relief, r == 0)
            })
            .collect(),
    }
}

/// The GPU side of [`FarSurface`]: two texture arrays (one layer per ring and set) and the ring
/// windows of both sets.
pub struct FarSurfaceGpu {
    normal: wgpu::Texture,
    material: wgpu::Texture,
    /// Array view of the normal / canopy / openness texture (`Rgba8Unorm`).
    pub normal_view: wgpu::TextureView,
    /// Array view of the material texture (`Rgba8Uint`).
    pub material_view: wgpu::TextureView,
    /// Uniform: per set and ring `(origin x, origin z, 1 / size, texel size)`; all zero until
    /// baked.
    pub rings: wgpu::Buffer,
}

impl FarSurfaceGpu {
    fn array_texture(
        device: &wgpu::Device,
        label: &str,
        format: wgpu::TextureFormat,
    ) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: SURFACE_SIZE as u32,
                height: SURFACE_SIZE as u32,
                depth_or_array_layers: (SURFACE_SETS * SURFACE_RINGS) as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        })
    }

    /// Creates the (still empty) textures and the ring window uniform.
    pub fn new(device: &wgpu::Device) -> Self {
        let normal = Self::array_texture(
            device,
            "smooth far surface normals",
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let material = Self::array_texture(
            device,
            "smooth far surface materials",
            wgpu::TextureFormat::Rgba8Uint,
        );
        let array = |t: &wgpu::Texture| {
            t.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            })
        };
        Self {
            normal_view: array(&normal),
            material_view: array(&material),
            normal,
            material,
            rings: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("smooth far surface rings"),
                size: (SURFACE_SETS * SURFACE_RINGS * 16) as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
        }
    }

    /// Uploads a freshly baked surface into set `set` (does nothing for an empty one). Returns the
    /// bytes written.
    pub fn upload(&self, queue: &wgpu::Queue, surface: &FarSurface, set: usize) -> u64 {
        let set = set % SURFACE_SETS;
        let mut bytes_written = 0u64;
        let mut windows = [[0.0f32; 4]; SURFACE_RINGS];
        for (r, ring) in surface.rings.iter().enumerate().take(SURFACE_RINGS) {
            for (texture, bytes) in [
                (
                    &self.normal,
                    bytemuck::cast_slice::<[u8; 4], u8>(&ring.normal),
                ),
                (
                    &self.material,
                    bytemuck::cast_slice::<[u8; 4], u8>(&ring.material),
                ),
            ] {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: 0,
                            y: 0,
                            z: (set * SURFACE_RINGS + r) as u32,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    bytes,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(4 * SURFACE_SIZE as u32),
                        rows_per_image: Some(SURFACE_SIZE as u32),
                    },
                    wgpu::Extent3d {
                        width: SURFACE_SIZE as u32,
                        height: SURFACE_SIZE as u32,
                        depth_or_array_layers: 1,
                    },
                );
                bytes_written += bytes.len() as u64;
            }
            windows[r] = [
                ring.origin_m.0,
                ring.origin_m.1,
                1.0 / ring.size_m,
                ring.size_m / SURFACE_SIZE as f32,
            ];
        }
        if !surface.rings.is_empty() {
            let offset = (set * SURFACE_RINGS * 16) as u64;
            queue.write_buffer(&self.rings, offset, bytemuck::cast_slice(&windows));
        }
        bytes_written
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 4096 m world of 4 m cells: a tilted plane with a ridge, two materials, a forest patch.
    fn world() -> FarTerrainData {
        let (w, h) = (1024usize, 1024usize);
        FarTerrainData {
            cells: (w, h),
            cell_m: 4.0,
            height_m: (0..w * h)
                .map(|k| 40.0 + 0.1 * (k % w) as f32 + 12.0 * ((k / w) as f32 * 0.02).sin())
                .collect(),
            water_level_m: Vec::new(),
            surface_material: (0..w * h)
                .map(|k| if k % w < 512 { 3 } else { 7 })
                .collect(),
            ground_material: Vec::new(),
            water_material: 1,
            canopy_height_m: (0..w * h)
                .map(|k| {
                    if (k % w) < 100 && (k / w) < 100 {
                        14.0
                    } else {
                        0.0
                    }
                })
                .collect(),
        }
    }

    #[test]
    fn rings_cover_their_windows_and_the_last_one_the_world() {
        let data = world();
        let s = bake_far_surface(&data, (2048.0, 2048.0), None);
        assert_eq!(s.rings.len(), SURFACE_RINGS);
        for (r, ring) in s.rings.iter().enumerate() {
            assert_eq!(ring.normal.len(), SURFACE_SIZE * SURFACE_SIZE);
            assert_eq!(ring.material.len(), SURFACE_SIZE * SURFACE_SIZE);
            if r < 3 {
                assert_eq!(ring.size_m, 2.0 * RING_EXTENTS_M[r]);
                assert_eq!(
                    ring.origin_m,
                    (2048.0 - RING_EXTENTS_M[r], 2048.0 - RING_EXTENTS_M[r])
                );
            } else {
                assert_eq!((ring.origin_m, ring.size_m), ((0.0, 0.0), 4096.0));
            }
        }
    }

    #[test]
    fn normals_are_unit_lean_downhill_and_vary_below_the_mesh_scale() {
        let data = world();
        let s = bake_far_surface(&data, (2048.0, 2048.0), None);
        let ring = &s.rings[0];
        let (mut sum_x, mut distinct) = (0.0f32, std::collections::BTreeSet::new());
        for t in &ring.normal {
            let (nx, nz) = (f32::from(t[0]) / 127.5 - 1.0, f32::from(t[1]) / 127.5 - 1.0);
            assert!(nx * nx + nz * nz < 1.0 + 1.0e-2, "{nx} {nz}");
            sum_x += nx;
            distinct.insert((t[0], t[1]));
        }
        // The plane rises towards +x, so the mean normal leans towards -x.
        assert!(sum_x < 0.0, "{sum_x}");
        // The erosion detail breaks the smooth plan gradient into many different normals.
        assert!(distinct.len() > 400, "{}", distinct.len());
    }

    #[test]
    fn materials_split_at_the_border_and_canopy_follows_the_forest() {
        let data = world();
        let s = bake_far_surface(&data, (2048.0, 2048.0), None);
        let ring = &s.rings[3];
        let texel = ring.size_m / SURFACE_SIZE as f32;
        let at = |x: f32, z: f32| {
            let (i, j) = ((x / texel) as usize, (z / texel) as usize);
            (
                ring.material[j * SURFACE_SIZE + i],
                ring.normal[j * SURFACE_SIZE + i],
            )
        };
        // Deep in either half only that material remains.
        let (m, _) = at(1000.0, 2000.0);
        assert_eq!((m[0], m[1], m[2]), (3, 3, 0));
        let (m, _) = at(3000.0, 2000.0);
        assert_eq!((m[0], m[1], m[2]), (7, 7, 0));
        // Across the border (x = 2048) both appear.
        let (m, _) = at(2040.0, 2000.0);
        assert!([m[0], m[1]].contains(&3) || [m[0], m[1]].contains(&7));
        // Canopy: dense in the forest corner, zero elsewhere.
        assert!(at(100.0, 100.0).1[2] > 200);
        assert_eq!(at(3000.0, 3000.0).1[2], 0);
    }

    /// 4096 m of parallel V-shaped valleys, 256 m from ridge to ridge, flanks at 27 degrees.
    fn valleys() -> FarTerrainData {
        let mut data = world();
        let w = data.cells.0;
        for (k, h) in data.height_m.iter_mut().enumerate() {
            let x = ((k % w) as f32 + 0.5) * data.cell_m;
            *h = 60.0 + 0.5 * (x.rem_euclid(256.0) - 128.0).abs();
        }
        data
    }

    #[test]
    fn valleys_are_less_open_than_planes_and_planes_than_ridges() {
        let data = valleys();
        let (valley, flank, ridge) = (
            terrain_openness(&data, 1024.0 + 128.0, 2000.0),
            terrain_openness(&data, 1024.0 + 64.0, 2000.0),
            terrain_openness(&data, 1024.0, 2000.0),
        );
        assert!(valley < 0.15, "{valley}");
        assert!((flank - 0.5).abs() < 0.1, "{flank}");
        assert!(ridge > 0.85, "{ridge}");
        // The slope itself does not count: a tilted plane is as open as a level one.
        let mut plane = world();
        let w = plane.cells.0;
        for (k, h) in plane.height_m.iter_mut().enumerate() {
            *h = 0.6 * (k % w) as f32 * plane.cell_m;
        }
        let o = terrain_openness(&plane, 2000.0, 2000.0);
        assert!((o - 0.5).abs() < 0.01, "{o}");
    }

    #[test]
    fn openness_is_bounded_also_on_cliffs_and_at_the_border() {
        let mut data = world();
        let w = data.cells.0;
        for (k, h) in data.height_m.iter_mut().enumerate() {
            *h = if (k % w / 8 + k / w / 8).is_multiple_of(2) {
                0.0
            } else {
                900.0
            };
        }
        for (x, z) in [
            (0.0, 0.0),
            (4096.0, 4096.0),
            (-50.0, 5000.0),
            (2048.0, 2048.0),
            (2064.0, 2040.0),
            (33.0, 4090.0),
        ] {
            let o = terrain_openness(&data, x, z);
            assert!((0.0..=1.0).contains(&o), "{x} {z}: {o}");
        }
    }

    #[test]
    fn every_ring_bakes_valleys_darker_and_the_thread_count_does_not_matter() {
        let data = valleys();
        let bake = |threads: usize| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .expect("pool")
                .install(|| bake_far_surface(&data, (2048.0, 2048.0), None))
        };
        let one = bake(1);
        for ring in &one.rings {
            let texel = ring.size_m / SURFACE_SIZE as f32;
            let at = |x: f32| {
                let i = ((x - ring.origin_m.0) / texel) as usize;
                ring.normal[SURFACE_SIZE / 2 * SURFACE_SIZE + i][3]
            };
            assert!(at(2048.0 + 128.0) < 60, "{}", at(2048.0 + 128.0));
            assert!(at(2048.0) > 195, "{}", at(2048.0));
        }
        for threads in [2, 7] {
            for (a, b) in one.rings.iter().zip(&bake(threads).rings) {
                assert_eq!(a.normal, b.normal, "{threads} threads");
                assert_eq!(a.material, b.material, "{threads} threads");
            }
        }
    }

    #[test]
    fn gullies_run_down_steep_ground_and_leave_flats_alone() {
        assert_eq!(gullies(100.0, 200.0, 0.05, 0.05), (0.0, 0.0));
        assert_eq!(pack_gully(0.0, 0.0), 15 << 3);
        assert_eq!(pack_gully(9.0, 9.0), 30 << 3 | 7);
        assert_eq!(pack_gully(-9.0, 0.0), 0);
        // On a slope along x the gullies alternate along z, and change little down the slope.
        let at = |x: f32, z: f32| gullies(x, z, 0.8, 0.0);
        let (mut across, mut down, mut floors) = (0.0f32, 0.0f32, 0);
        for k in 0..400 {
            let (x, z) = (31.0 * (k % 20) as f32, 47.0 * (k / 20) as f32);
            let (s, floor) = at(x, z);
            assert!(s.abs() <= GULLY_RANGE && (0.0..=1.0).contains(&floor));
            across += (at(x, z + 3.0).0 - s).abs();
            down += (at(x + 3.0, z).0 - s).abs();
            floors += usize::from(floor > 0.4);
        }
        assert!(across > 2.0 * down, "{across} {down}");
        assert!((40..300).contains(&floors), "{floors}");
    }

    #[test]
    fn the_gully_constants_match_the_shader() {
        let wgsl = include_str!("../assets/shaders/smooth_terrain.wgsl");
        for line in [
            format!(
                "const GULLY_M: vec3<f32> = vec3<f32>({:.1}, {:.1},",
                GULLY_M[0], GULLY_M[1]
            ),
            format!("const GULLY_CYCLES: f32 = {GULLY_CYCLES:.1};"),
            format!("const GULLY_RANGE: f32 = {GULLY_RANGE:.1};"),
            format!("GULLY_M.x, {:#x}u)", GULLY_SALTS[0]),
            format!("GULLY_M.y, {:#x}u)", GULLY_SALTS[1]),
        ] {
            assert!(wgsl.contains(&line), "{line}");
        }
    }

    #[test]
    fn baking_is_deterministic_and_degenerate_data_bakes_nothing() {
        let data = world();
        let a = bake_far_surface(&data, (1024.0, 1024.0), None);
        let b = bake_far_surface(&data, (1024.0, 1024.0), None);
        for (x, y) in a.rings.iter().zip(&b.rings) {
            assert_eq!(x.normal, y.normal);
            assert_eq!(x.material, y.material);
        }
        let mut bad = world();
        bad.cells = (1, 1);
        assert!(bake_far_surface(&bad, (0.0, 0.0), None).rings.is_empty());
    }
}
