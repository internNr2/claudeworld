//! The per-chunk scan: finds unsupported voxels, sinking voxels, unstable slopes and failing
//! cohesive faces in the columns of one chunk, from a read-only world. Results are proposals; they
//! are applied serially in chunk order (see `lib.rs`).

use crate::props::{
    Class, FIELD_CAPACITY_SATURATION, Props, REMOLDED_STATE_BIT, Reader, WATER_UNIT_WEIGHT_N_M3,
};
use crate::rules::{
    CrestColumn, DIRS, MIN_WATER_FRACTION, VoxelStrength, Wedge, find_slip, find_wedge_in,
    slide_target, unstable_dirs,
};
use cw_core::consts::{BRICK_SIZE, CHUNK_SIZE, CHUNK_VOLUME, VOXEL_SIZE_M};
use cw_core::coords::{ChunkPos, VoxelPos, chunk_brick_coords};
use cw_core::glam::{IVec3, UVec3};
use cw_core::rng::Pcg32;
use cw_sim::{RootCohesion, SoilMoisture};
use cw_voxel::{Brick, BrickArray, ChunkSlot, ColumnMask, Voxel, VoxelWorld};
use std::cell::Cell;

/// What a scan wants done in one chunk.
#[derive(Default)]
pub struct ChunkProposals {
    /// Granular voxels with nothing (or only falling grains) below.
    pub falls: Vec<(IVec3, Voxel)>,
    /// Granular voxels directly above a lighter liquid: swap places.
    pub sinks: Vec<(IVec3, Voxel)>,
    /// Slides: `(source, source voxel, destination)`.
    pub slides: Vec<(IVec3, Voxel, IVec3)>,
    /// Failing cohesive faces.
    pub wedges: Vec<Wedge>,
    /// Whether anything is unstable here (even if a coin flip postponed it): the chunk must
    /// stay awake.
    pub busy: bool,
    /// Columns that were scanned (0: nothing the chunk reads has changed and nothing was unstable).
    pub scanned_columns: u32,
}

impl ChunkProposals {
    /// Whether the scan found nothing to do and nothing that keeps the chunk awake (the
    /// result then only depends on what the scan read, not on random numbers).
    pub fn is_stable(&self) -> bool {
        !self.busy
            && self.falls.is_empty()
            && self.sinks.is_empty()
            && self.slides.is_empty()
            && self.wedges.is_empty()
    }
}

/// Reusable per-thread scratch memory.
pub struct Scratch {
    vox: Vec<Voxel>,
    cls: Vec<Class>,
    /// Per brick: its voxel when the brick holds a single value.
    uniform: [Option<Voxel>; BRICKS_PER_CHUNK],
    /// Strength sums of the crest column being tested (reused to avoid allocating).
    crest: CrestColumn,
}

impl Default for Scratch {
    fn default() -> Self {
        Self {
            vox: vec![Voxel::AIR; CHUNK_VOLUME],
            cls: vec![Class::Gas; CHUNK_VOLUME],
            uniform: [None; BRICKS_PER_CHUNK],
            crest: CrestColumn::default(),
        }
    }
}

/// Bricks along one axis of a chunk.
const BRICKS_PER_AXIS: i32 = CHUNK_SIZE / BRICK_SIZE;
/// Bricks per chunk.
const BRICKS_PER_CHUNK: usize = (BRICKS_PER_AXIS * BRICKS_PER_AXIS * BRICKS_PER_AXIS) as usize;

/// Index of the brick containing the chunk-local cell (same order as the chunk's bricks).
#[inline]
fn brick_index(x: i32, y: i32, z: i32) -> usize {
    ((x / BRICK_SIZE) + BRICKS_PER_AXIS * ((y / BRICK_SIZE) + BRICKS_PER_AXIS * (z / BRICK_SIZE)))
        as usize
}

#[inline]
fn idx(x: i32, y: i32, z: i32) -> usize {
    (x + CHUNK_SIZE * (y + CHUNK_SIZE * z)) as usize
}

/// Whether the chunk-local cell is inside the chunk (every coordinate in `0..CHUNK_SIZE`).
#[inline]
fn in_chunk(l: IVec3) -> bool {
    const { assert!(CHUNK_SIZE.count_ones() == 1) };
    (l.x | l.y | l.z) & !(CHUNK_SIZE - 1) == 0
}

/// What lies directly below the cell being scanned.
#[derive(Clone, Copy, PartialEq)]
enum Below {
    /// Supports grains.
    Support,
    /// Gas, or granular matter that is itself falling.
    Falling,
    /// A liquid of this density in kg/m3.
    Liquid(f32),
}

/// Whether the chunk holds any granular matter (otherwise a scan has nothing to do).
pub(crate) fn has_granular(world: &VoxelWorld, props: &Props, pos: ChunkPos) -> bool {
    let granular = |v: Voxel| props.class_of(v) == Class::Granular;
    match world.slot(pos) {
        None => false,
        Some(ChunkSlot::Uniform(v)) => granular(*v),
        Some(ChunkSlot::Mixed(c)) => c.bricks().any(|(_, brick)| match brick {
            Brick::Uniform(v) => granular(*v),
            Brick::Palette(p) => p.entries().iter().any(|&v| granular(v)),
            Brick::Dense(d) => d.iter().any(|&v| granular(v)),
        }),
    }
}

/// Index of the stack of bricks that holds the chunk-local column `(x, z)`.
#[inline]
fn stack_index(x: i32, z: i32) -> i32 {
    x / BRICK_SIZE + BRICKS_PER_AXIS * (z / BRICK_SIZE)
}

/// The brick stacks (bit [`stack_index`]) that hold a column of the mask.
fn brick_stacks(columns: &ColumnMask) -> u16 {
    let mut out = 0;
    for (z, &row) in columns.0.iter().enumerate().filter(|(_, r)| **r != 0) {
        for x in (0..CHUNK_SIZE).step_by(BRICK_SIZE as usize) {
            if row >> x & 0xff != 0 {
                out |= 1 << stack_index(x, z as i32);
            }
        }
    }
    out
}

/// Copies the brick stacks `stacks` of a chunk that [`has_granular`] into the scratch arrays.
fn load(world: &VoxelWorld, props: &Props, pos: ChunkPos, stacks: u16, s: &mut Scratch) {
    match world.slot(pos) {
        None => {}
        Some(ChunkSlot::Uniform(v)) => {
            s.vox.fill(*v);
            s.cls.fill(Class::Granular);
            s.uniform.fill(Some(*v));
        }
        Some(ChunkSlot::Mixed(c)) => {
            let mut tmp: BrickArray = [Voxel::AIR; 512];
            for (bi, brick) in c.bricks() {
                let b = chunk_brick_coords(bi).as_ivec3() * BRICK_SIZE;
                if stacks >> stack_index(b.x, b.z) & 1 == 0 {
                    continue;
                }
                if let Brick::Uniform(v) = brick {
                    // A single value: fill rows, no per-voxel lookups.
                    s.uniform[bi] = Some(*v);
                    let class = props.class_of(*v);
                    for z in 0..BRICK_SIZE {
                        for y in 0..BRICK_SIZE {
                            let dst = idx(b.x, b.y + y, b.z + z);
                            s.vox[dst..dst + BRICK_SIZE as usize].fill(*v);
                            s.cls[dst..dst + BRICK_SIZE as usize].fill(class);
                        }
                    }
                    continue;
                }
                s.uniform[bi] = None;
                brick.write_to(&mut tmp);
                for z in 0..BRICK_SIZE {
                    for y in 0..BRICK_SIZE {
                        let src = (BRICK_SIZE * (y + BRICK_SIZE * z)) as usize;
                        let dst = idx(b.x, b.y + y, b.z + z);
                        for x in 0..BRICK_SIZE as usize {
                            let v = tmp[src + x];
                            s.vox[dst + x] = v;
                            s.cls[dst + x] = props.class_of(v);
                        }
                    }
                }
            }
        }
    }
}

/// The fields a scan reads besides the voxels.
#[derive(Clone, Copy, Default)]
pub(crate) struct Fields<'a> {
    /// Soil moisture and surface water, `None` when all soil is dry.
    pub moisture: Option<&'a dyn SoilMoisture>,
    /// Root cohesion, `None` when there are no roots.
    pub roots: Option<&'a dyn RootCohesion>,
}

impl Fields<'_> {
    /// Whether there is any field.
    pub(crate) fn any(&self) -> bool {
        self.moisture.is_some() || self.roots.is_some()
    }

    /// Whether there is a moisture field.
    pub(crate) fn has_moisture(&self) -> bool {
        self.moisture.is_some()
    }

    /// The roots in the column `(x, z)`: cohesion and depth, as bits.
    pub(crate) fn root_key(&self, x: i32, z: i32) -> u64 {
        self.roots.map_or(0, |r| {
            u64::from(r.cohesion_pa_at_voxel(x, z).to_bits()) << 32
                | u64::from(r.root_depth_m_at_voxel(x, z).to_bits())
        })
    }

    /// Everything the scan of the column `(x, z)` reads from the moisture at that column, as one
    /// value: equal values give equal scans.
    pub(crate) fn soil_key(&self, x: i32, z: i32) -> u64 {
        let s = moisture_at(self.moisture, IVec3::new(x, 0, z));
        // Whether an exposed voxel lies under water depends on the whole voxels of the level.
        let level = self
            .moisture
            .and_then(|m| m.water_surface_at_voxel(x, z))
            .map_or(i32::MIN, |w| w.floor() as i32);
        u64::from(s.to_bits()) << 32 | u64::from(level as u32)
    }

    /// What the face test reads of the water level over a toe column `(x, z)`: which soil layers
    /// of a crest have their centre below the water (levels between two centres are the same).
    pub(crate) fn water_key(&self, x: i32, z: i32) -> i64 {
        self.moisture
            .and_then(|m| m.water_surface_at_voxel(x, z))
            .map_or(i64::MIN, |w| (0.5 - f64::from(w)).floor() as i64)
    }
}

/// What a scan learned about the columns it looked at (see [`crate::columns`]).
#[derive(Clone, Copy, Default)]
pub(crate) struct ScanColumns {
    /// Columns with something unstable.
    pub hot: ColumnMask,
    /// Columns with cohesive soil steeper than its angle of repose that holds.
    pub steep: ColumnMask,
    /// Columns whose wet slip test could fail if the soil were saturated: the only ones, with the
    /// steep ones, whose scan depends on the moisture as long as nothing else changes.
    pub slippery: ColumnMask,
    /// Whether the chunk holds granular matter.
    pub granular: bool,
}

/// Scans one chunk. `rng` is the chunk's stream for this tick; every random draw is made in
/// scan order, so results are a pure function of the world, the tick, the chunk and the
/// moisture field. `moisture` makes cohesion depend on the saturation of the soil and enables
/// the shallow slip test of wet slopes (without it all soil is dry). `roots` adds the cohesion
/// of plant roots to intact cohesive soil down to the root depth (without it there are none).
#[allow(clippy::too_many_arguments)]
pub fn scan_chunk(
    world: &VoxelWorld,
    props: &Props,
    pos: ChunkPos,
    scratch: &mut Scratch,
    rng: &mut Pcg32,
    slide_probability: f32,
    moisture: Option<&dyn SoilMoisture>,
    roots: Option<&dyn RootCohesion>,
) -> ChunkProposals {
    let fields = Fields { moisture, roots };
    let all = &ColumnMask::FULL;
    scan_columns(
        world,
        props,
        pos,
        all,
        &ColumnMask::EMPTY,
        scratch,
        rng,
        slide_probability,
        &fields,
    )
    .0
}

/// [`scan_chunk`] of the columns in `columns` only (in the same order), and what it learned
/// about them. Those in `firm` are known not to slip however wet they are.
#[allow(clippy::too_many_arguments)]
pub(crate) fn scan_columns(
    world: &VoxelWorld,
    props: &Props,
    pos: ChunkPos,
    columns: &ColumnMask,
    firm: &ColumnMask,
    scratch: &mut Scratch,
    rng: &mut Pcg32,
    slide_probability: f32,
    fields: &Fields<'_>,
) -> (ChunkProposals, ScanColumns) {
    let mut out = ChunkProposals::default();
    let mut found = ScanColumns::default();
    if !has_granular(world, props, pos) {
        return (out, found);
    }
    found.granular = true;
    out.scanned_columns = columns.count();
    let Fields { moisture, roots } = *fields;
    // Only the brick stacks with a column to scan are decoded; the rest is read from the world.
    let stacks = brick_stacks(columns);
    load(world, props, pos, stacks, scratch);
    let origin = pos.origin().0;
    let cls = &scratch.cls;
    let vox = &scratch.vox;
    let crest = &mut scratch.crest;
    let reader = Reader::new(world, props);
    let class_at = |p: IVec3| -> Class {
        let l = p - origin;
        if in_chunk(l) && stacks >> stack_index(l.x, l.z) & 1 != 0 {
            cls[idx(l.x, l.y, l.z)]
        } else {
            reader.class(p)
        }
    };
    // The saturation is a property of the column: consecutive lookups of the same column (the
    // layers of a crest or slip column) share one field lookup.
    let column_saturation = Cell::new((i32::MIN, i32::MIN, 0.0f32));
    let saturation_at = |p: IVec3| -> f32 {
        let (cx, cz, s) = column_saturation.get();
        if cx == p.x && cz == p.z {
            return s;
        }
        let s = moisture_at(moisture, p);
        column_saturation.set((p.x, p.z, s));
        s
    };
    // The roots of a column (cohesion in Pa, depth in voxels) likewise.
    let column_roots = Cell::new((i32::MIN, i32::MIN, 0.0f32, 0i32));
    let roots_at = |p: IVec3| -> f32 {
        let Some(r) = roots else { return 0.0 };
        let (cx, cz, c, depth_voxels) = column_roots.get();
        let (c, depth_voxels) = if cx == p.x && cz == p.z {
            (c, depth_voxels)
        } else {
            let c = r.cohesion_pa_at_voxel(p.x, p.z).max(0.0);
            let depth_m = r.root_depth_m_at_voxel(p.x, p.z);
            // Depth zero: not specified, the roots act at every depth.
            let depth_voxels = if c <= 0.0 {
                0
            } else if depth_m > 0.0 {
                (depth_m / VOXEL_SIZE_M).ceil() as i32
            } else {
                i32::MAX
            };
            column_roots.set((p.x, p.z, c, depth_voxels));
            (c, depth_voxels)
        };
        if c <= 0.0 {
            return 0.0;
        }
        // The voxel is rooted when fewer soil voxels than the root depth lie above it.
        let mut above = 0;
        while above < depth_voxels && class_at(p + IVec3::Y * (above + 1)) == Class::Granular {
            above += 1;
        }
        if above < depth_voxels { c } else { 0.0 }
    };
    let strength_at = |p: IVec3| -> Option<VoxelStrength> {
        let l = p - origin;
        let v = if in_chunk(l) && stacks >> stack_index(l.x, l.z) & 1 != 0 {
            vox[idx(l.x, l.y, l.z)]
        } else {
            world.get(VoxelPos(p))
        };
        props.granular(v.material()).map(|g| {
            let saturation = saturation_at(p);
            // Roots reinforce the intact soil fabric only; remolded debris has none.
            let intact = v.state() & REMOLDED_STATE_BIT == 0;
            let root_pa = if intact && g.is_cohesive(v.state()) {
                roots_at(p)
            } else {
                0.0
            };
            VoxelStrength {
                cohesion_pa: if intact {
                    g.cohesion_at(saturation) + root_pa
                } else {
                    0.0
                },
                unit_weight_n_m3: g.wet_unit_weight_n_m3(saturation) as f32,
                repose_rad: g.repose_rad,
                submerged_cohesion_pa: if intact {
                    g.cohesion_at(1.0) + root_pa
                } else {
                    0.0
                },
                buoyant_unit_weight_n_m3: g.buoyant_unit_weight_n_m3() as f32,
            }
        })
    };
    let water_surface_at =
        |p: IVec3| -> Option<f32> { moisture.and_then(|m| m.water_surface_at_voxel(p.x, p.z)) };

    let mut coin = SlideCoin {
        rng,
        probability: slide_probability,
    };
    for z in 0..CHUNK_SIZE {
        let mut row = columns.0[z as usize];
        while row != 0 {
            let x = row.trailing_zeros() as i32;
            row &= row - 1;
            let mut column = Column {
                firm: firm.contains(x as usize, z as usize),
                ..Column::default()
            };
            let mut below = support_below(world, props, pos, x, z);
            let mut y = 0;
            while y < CHUNK_SIZE {
                if y % BRICK_SIZE == 0
                    && let Some(v) = scratch.uniform[brick_index(x, y, z)]
                {
                    // A uniform brick that is not granular holds nothing to scan: only what
                    // lies below the next brick layer matters.
                    let class = props.class_of(v);
                    if class != Class::Granular {
                        below = match class {
                            Class::Gas => Below::Falling,
                            Class::Liquid => Below::Liquid(props.density_of(v.material())),
                            _ => Below::Support,
                        };
                        y += BRICK_SIZE;
                        continue;
                    }
                    if below == Below::Support {
                        // Supported granular brick: every cell but the top layer has granular
                        // matter above it, so nothing there is exposed.
                        y += BRICK_SIZE - 1;
                    }
                }
                let i = idx(x, y, z);
                match cls[i] {
                    Class::Gas => below = Below::Falling,
                    Class::Solid => below = Below::Support,
                    Class::Liquid => below = Below::Liquid(props.density_of(vox[i].material())),
                    Class::Granular => {
                        let v = vox[i];
                        let p = origin + IVec3::new(x, y, z);
                        match below {
                            Below::Falling => {
                                out.falls.push((p, v));
                                column.hot = true;
                            }
                            Below::Liquid(d) if d < props.density_of(v.material()) => {
                                out.sinks.push((p, v));
                                column.hot = true;
                                below = Below::Support;
                            }
                            _ => {
                                below = Below::Support;
                                // Covered by granular or other matter: not exposed.
                                if y + 1 < CHUNK_SIZE && cls[i + CHUNK_SIZE as usize] != Class::Gas
                                {
                                    y += 1;
                                    continue;
                                }
                                scan_exposed(
                                    &class_at,
                                    &strength_at,
                                    &water_surface_at,
                                    &saturation_at,
                                    crest,
                                    props,
                                    p,
                                    v,
                                    &mut coin,
                                    &mut out,
                                    &mut column,
                                );
                            }
                        }
                    }
                }
                y += 1;
            }
            if column.hot {
                out.busy = true;
                found.hot.insert(x as usize, z as usize);
            }
            if column.steep {
                found.steep.insert(x as usize, z as usize);
            }
            if column.slippery {
                found.slippery.insert(x as usize, z as usize);
            }
        }
    }
    (out, found)
}

/// What the scan of one column found.
#[derive(Default)]
struct Column {
    /// Known before the scan: the soil holds even saturated.
    firm: bool,
    /// Something is unstable.
    hot: bool,
    /// Cohesive soil steeper than its angle of repose holds.
    steep: bool,
    /// Soil that could slip if it were saturated.
    slippery: bool,
}

/// What supports the grains of the column `(x, z)` (chunk-local) of chunk `pos`, looking at the
/// cells below the chunk: walks down through granular matter for at most two chunks. Same
/// result as classifying every cell with [`Reader::class`] (outside the bounds is solid,
/// unloaded chunks are solid when edits need loaded chunks and gas otherwise), but with one
/// chunk lookup per level and whole uniform bricks at a time.
fn support_below(world: &VoxelWorld, props: &Props, pos: ChunkPos, x: i32, z: i32) -> Below {
    let bounds = world.bounds();
    let origin = pos.origin().0;
    let classify = |v: Voxel| match props.class_of(v) {
        Class::Gas => Some(Below::Falling),
        Class::Solid => Some(Below::Support),
        Class::Liquid => Some(Below::Liquid(props.density_of(v.material()))),
        Class::Granular => None,
    };
    for level in 1..=2 {
        let cp = ChunkPos::new(pos.0.x, pos.0.y - level, pos.0.z);
        // World y of the top cell of this chunk, and of its bottom cell.
        let top_y = origin.y - CHUNK_SIZE * (level - 1) - 1;
        let bottom_y = top_y - (CHUNK_SIZE - 1);
        if !bounds.contains(VoxelPos(IVec3::new(origin.x + x, top_y, origin.z + z))) {
            return Below::Support;
        }
        let chunk = match world.slot(cp) {
            None if world.edits_need_loaded() => return Below::Support,
            None => return Below::Falling,
            Some(ChunkSlot::Uniform(v)) => {
                match classify(*v) {
                    Some(b) => return b,
                    // Granular all the way down: solid ground below the bounds ends it.
                    None if bottom_y < bounds.min.0.y => return Below::Support,
                    None => continue,
                }
            }
            Some(ChunkSlot::Mixed(c)) => c,
        };
        let mut ly = CHUNK_SIZE - 1;
        while ly >= 0 {
            let y = bottom_y + ly;
            if y < bounds.min.0.y {
                return Below::Support;
            }
            let brick = chunk.brick_at(brick_index(x, ly, z));
            if ly % BRICK_SIZE == BRICK_SIZE - 1
                && let Brick::Uniform(v) = brick
            {
                match classify(*v) {
                    Some(b) => return b,
                    None if y - (BRICK_SIZE - 1) >= bounds.min.0.y => {
                        ly -= BRICK_SIZE;
                        continue;
                    }
                    None => {}
                }
            }
            let v = brick.get(UVec3::new(
                (x % BRICK_SIZE) as u32,
                (ly % BRICK_SIZE) as u32,
                (z % BRICK_SIZE) as u32,
            ));
            match classify(v) {
                Some(b) => return b,
                None => ly -= 1,
            }
        }
    }
    Below::Support
}

/// The random stream and the per-tick probability that an unstable voxel moves.
struct SlideCoin<'a> {
    rng: &'a mut Pcg32,
    probability: f32,
}

/// Saturation of the soil under the voxel `p` (dry where the field has no data or there is none).
fn moisture_at(moisture: Option<&dyn SoilMoisture>, p: IVec3) -> f32 {
    let s = moisture
        .and_then(|m| m.saturation_at_voxel(p.x, p.z))
        .unwrap_or(0.0);
    // Soil at field capacity or drier counts as dry: generated terrain is verified stable with
    // the dry strength (task E), and the world starts at field capacity.
    if s <= FIELD_CAPACITY_SATURATION + 0.02 {
        0.0
    } else {
        s
    }
}

/// Slope and face tests for a supported granular voxel; does nothing unless the cell above is gas.
#[allow(clippy::too_many_arguments)]
fn scan_exposed(
    class_at: &impl Fn(IVec3) -> Class,
    strength_at: &impl Fn(IVec3) -> Option<VoxelStrength>,
    water_surface_at: &impl Fn(IVec3) -> Option<f32>,
    saturation_at: &impl Fn(IVec3) -> f32,
    crest: &mut CrestColumn,
    props: &Props,
    p: IVec3,
    v: Voxel,
    coin: &mut SlideCoin<'_>,
    out: &mut ChunkProposals,
    column: &mut Column,
) {
    if class_at(p + IVec3::Y) != Class::Gas {
        return;
    }
    let Some(g) = props.granular(v.material()) else {
        return;
    };
    // Wet slopes: a shallow slip with pore pressure, before the dry-soil rules. A slope under
    // the surface water is hydrostatic (the buoyancy acts on the driving and the resisting
    // weight alike, there is no seepage force): it has no pore pressure slip, only the
    // friction rules and the face test with the saturated strength and the buoyant weight.
    //
    // Only intact cohesive soil slips this way: debris that already moved (remolded) is governed
    // by the angle of repose, and re-testing it every tick while it stays wet would never end.
    if !column.firm && g.is_cohesive(v.state()) {
        // The factor of safety only falls as the soil soaks beyond field capacity: the pore
        // pressure grows faster than the weight of the water, and the registry rejects soil that
        // gains cohesion. What would hold saturated holds now.
        let soaked = |q: IVec3| {
            strength_at(q).map(|s| VoxelStrength {
                cohesion_pa: s.submerged_cohesion_pa,
                unit_weight_n_m3: s.buoyant_unit_weight_n_m3 + WATER_UNIT_WEIGHT_N_M3 as f32,
                ..s
            })
        };
        if find_slip(class_at, &soaked, p, 1.0).is_some() {
            column.slippery = true;
            let submerged = water_surface_at(p).is_some_and(|w| w >= p.y as f32 + 1.0);
            let saturation = saturation_at(p);
            if !submerged
                && saturation > FIELD_CAPACITY_SATURATION + 0.5 * MIN_WATER_FRACTION as f32
                && let Some(w) = find_slip(class_at, strength_at, p, saturation)
            {
                out.wedges.push(w);
                column.hot = true;
                return;
            }
        }
    }
    let mask = unstable_dirs(class_at, p, g);
    if mask == 0 {
        return;
    }
    if g.is_cohesive(v.state()) {
        // Intact cohesive soil holds slopes steeper than its repose angle up to the critical
        // height; only axis-aligned faces are evaluated, a failure removes a whole wedge.
        column.steep = true;
        crest.reset();
        for (i, &dir) in DIRS.iter().enumerate().take(4) {
            if mask & (1 << i) != 0
                && let Some(w) =
                    find_wedge_in(crest, class_at, strength_at, water_surface_at, p, dir)
            {
                out.wedges.push(w);
                column.hot = true;
            }
        }
        return;
    }
    column.hot = true;
    let n = mask.count_ones();
    let pick = coin.rng.next_u32() % n;
    let flip = coin.rng.next_f32();
    if flip >= coin.probability {
        return;
    }
    let mut seen = 0;
    for (i, &(dx, dz)) in DIRS.iter().enumerate() {
        if mask & (1 << i) != 0 {
            if seen == pick {
                out.slides.push((p, v, slide_target(class_at, p, (dx, dz))));
                return;
            }
            seen += 1;
        }
    }
}
