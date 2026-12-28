//! Which columns of a chunk have to be scanned again.
//!
//! A scan of a column ([`crate::scan`]) is a pure function of the voxels, the moisture and the
//! roots it reads, plus random numbers that are only drawn for voxels that are unstable. So a
//! column whose last scan found it stable needs no other look until one of those inputs changes,
//! and one that was unstable (*hot*) is scanned every tick. Scanning just the changed and the hot
//! columns, in the order of a full scan, gives bit for bit the results of scanning every column.
//!
//! What a column reads, and so which columns an edit at voxel `q` makes *dirty*:
//!
//! * its support, down through the granular matter of two chunks: the column of `q`, up to two
//!   chunks above it;
//! * the slope test ([`crate::rules::unstable_dirs`]): the eight rays of
//!   [`REACH_CELLS`] columns, not higher than the voxel tested and at most
//!   [`Props::max_allowed_drop`] below it. Only a cell that *becomes gas* can make a stable slope
//!   unstable, one that is filled cannot;
//! * the wet slip test ([`crate::rules::find_slip`]): [`SLOPE_STENCIL_CELLS`] columns along the
//!   axes, up to 9 voxels above and 8 below;
//! * the face test ([`crate::rules::find_wedge`]): the four axis rays of
//!   [`crate::rules::WEDGE_REACH_CELLS`] columns down to [`MAX_FACE_DROP_CELLS`]. Only cohesive
//!   soil that is steeper than its angle of repose gets that far; those columns are remembered as
//!   *steep*, and only they are scanned again after an edit (or a change of the water level) in
//!   their row or column of this or the next chunk.
//!
//! Moisture and roots act on their own column; they are compared cell by cell with what the last
//! scan saw. Moisture matters only to steep columns and to those that would slip if they were
//! saturated (*slippery*): the factor of safety falls as the soil soaks. An edit inside a chunk that has never been scanned needs no record: the first scan
//! takes every column.

use crate::props::{Props, REACH_CELLS};
use crate::rules::{MAX_FACE_DROP_CELLS, SLOPE_STENCIL_CELLS};
use crate::scan::{Fields, ScanColumns};
use cw_core::consts::CHUNK_SIZE;
use cw_core::coords::ChunkPos;
use cw_sim::units::{CELL_VOXELS, CELLS_PER_CHUNK};
use cw_voxel::{ChunkEdit, ColumnMask, EditBox};
use rustc_hash::FxHashMap;

/// Chunk edge as an index.
const N: usize = CHUNK_SIZE as usize;
/// Moisture and root cells of a chunk.
const CELLS: usize = (CELLS_PER_CHUNK * CELLS_PER_CHUNK) as usize;
/// How far above a voxel the wet slip test looks for the surface of a neighbouring column.
const SLIP_LOOK_UP_CELLS: i32 = 9;
/// The most chunks below a voxel that its support is looked for in.
const SUPPORT_CHUNKS: i32 = 2;
/// The chunk itself and its four horizontal neighbours along the axes, `(dx, dz)`.
const CROSS: [(i32, i32); 5] = [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)];

/// The water levels that the face test of a chunk can see: per chunk of [`CROSS`], per cell.
type WaterLevels = [[i64; CELLS]; CROSS.len()];

/// What is remembered about the columns of one chunk between scans.
#[derive(Clone, Debug)]
pub(crate) struct ChunkColumns {
    /// Columns with a changed input.
    dirty: ColumnMask,
    /// Columns whose last scan found something unstable.
    hot: ColumnMask,
    /// Columns with cohesive soil steeper than its angle of repose that holds.
    steep: ColumnMask,
    /// Columns that could slip if they were saturated.
    slippery: ColumnMask,
    /// Columns in which something changed that this verdict (`slippery`) depends on.
    slip_dirty: ColumnMask,
    /// Rows (`z`) and columns (`x`) in which a face within reach may have changed.
    face_rows: u32,
    face_cols: u32,
    /// Whether the last scan found granular matter; without any, moisture and roots are not read.
    granular: bool,
    /// Moisture and roots per cell at the last scan (see [`Fields::soil_key`] and
    /// [`Fields::root_key`]).
    soil: [u64; CELLS],
    roots: [u64; CELLS],
    /// Water levels at the last scan; kept only while there are steep columns.
    water: Option<Box<WaterLevels>>,
}

impl Default for ChunkColumns {
    fn default() -> Self {
        Self {
            dirty: ColumnMask::FULL,
            hot: ColumnMask::EMPTY,
            steep: ColumnMask::EMPTY,
            slippery: ColumnMask::EMPTY,
            slip_dirty: ColumnMask::FULL,
            face_rows: 0,
            face_cols: 0,
            granular: false,
            soil: [0; CELLS],
            roots: [0; CELLS],
            water: None,
        }
    }
}

/// The voxel column at the corner of cell `i` of `chunk`.
fn cell_column(chunk: ChunkPos, i: usize) -> (i32, i32) {
    let o = chunk.origin().0;
    let i = i as i32;
    (
        o.x + i % CELLS_PER_CHUNK * CELL_VOXELS,
        o.z + i / CELLS_PER_CHUNK * CELL_VOXELS,
    )
}

/// The rows (or columns) of cell row `k`.
fn cell_bits(k: usize) -> u32 {
    ((1u32 << CELL_VOXELS) - 1) << (k as i32 * CELL_VOXELS)
}

fn water_levels(fields: &Fields<'_>, chunk: ChunkPos) -> Box<WaterLevels> {
    let mut out = Box::new([[0; CELLS]; CROSS.len()]);
    for (levels, (dx, dz)) in out.iter_mut().zip(CROSS) {
        let c = ChunkPos::new(chunk.0.x + dx, chunk.0.y, chunk.0.z + dz);
        for (i, level) in levels.iter_mut().enumerate() {
            let (x, z) = cell_column(c, i);
            *level = fields.water_key(x, z);
        }
    }
    out
}

impl ChunkColumns {
    /// Marks every column dirty.
    #[cfg(test)]
    pub(crate) fn mark_all(&mut self) {
        self.dirty = ColumnMask::FULL;
        self.slip_dirty = ColumnMask::FULL;
    }

    /// The columns to scan now: dirty, hot, steep with a changed face, or with changed moisture
    /// or roots. Remembers the fields as they are now.
    pub(crate) fn take(&mut self, fields: &Fields<'_>, chunk: ChunkPos) -> ColumnMask {
        let mut scan = std::mem::take(&mut self.dirty);
        scan.union_with(&self.hot);
        if self.granular && fields.any() {
            for i in 0..CELLS {
                let (x, z) = cell_column(chunk, i);
                let (soil, roots) = (fields.soil_key(x, z), fields.root_key(x, z));
                let soaked = soil != std::mem::replace(&mut self.soil[i], soil);
                let regrown = roots != std::mem::replace(&mut self.roots[i], roots);
                if soaked || regrown {
                    let bits = cell_bits(i % CELLS_PER_CHUNK as usize);
                    let z0 = i / CELLS_PER_CHUNK as usize * CELL_VOXELS as usize;
                    for z in z0..z0 + CELL_VOXELS as usize {
                        if regrown {
                            scan.0[z] |= bits;
                            self.slip_dirty.0[z] |= bits;
                        } else {
                            scan.0[z] |= bits & (self.slippery.0[z] | self.steep.0[z]);
                        }
                    }
                }
            }
        }
        if let Some(seen) = &mut self.water {
            let now = water_levels(fields, chunk);
            for (k, (a, b)) in now.iter().zip(seen.iter()).enumerate() {
                let (dx, dz) = CROSS[k];
                for i in (0..CELLS).filter(|&i| a[i] != b[i]) {
                    if dz == 0 {
                        self.face_rows |= cell_bits(i / CELLS_PER_CHUNK as usize);
                    }
                    if dx == 0 {
                        self.face_cols |= cell_bits(i % CELLS_PER_CHUNK as usize);
                    }
                }
            }
            *seen = now;
        }
        let rows = std::mem::take(&mut self.face_rows);
        let cols = std::mem::take(&mut self.face_cols);
        for (z, (row, steep)) in scan.0.iter_mut().zip(&self.steep.0).enumerate() {
            *row |= steep & if rows >> z & 1 != 0 { u32::MAX } else { cols };
        }
        scan
    }

    /// The columns that are known not to slip even if they were saturated.
    pub(crate) fn firm(&self) -> ColumnMask {
        ColumnMask(std::array::from_fn(|z| {
            !(self.slippery.0[z] | self.slip_dirty.0[z])
        }))
    }

    /// Records what the scan of the columns `scanned` found.
    pub(crate) fn store(
        &mut self,
        scanned: &ColumnMask,
        found: &ScanColumns,
        fields: &Fields<'_>,
        chunk: ChunkPos,
    ) {
        for z in 0..N {
            let keep = !scanned.0[z];
            self.hot.0[z] = self.hot.0[z] & keep | found.hot.0[z];
            self.steep.0[z] = self.steep.0[z] & keep | found.steep.0[z];
            self.slippery.0[z] = self.slippery.0[z] & keep | found.slippery.0[z];
            self.slip_dirty.0[z] &= keep;
        }
        if found.granular && !self.granular {
            // The fields were not looked at while there was nothing granular.
            for i in 0..CELLS {
                let (x, z) = cell_column(chunk, i);
                self.soil[i] = fields.soil_key(x, z);
                self.roots[i] = fields.root_key(x, z);
            }
        }
        self.granular = found.granular;
        if self.steep.is_empty() || !fields.has_moisture() {
            self.water = None;
        } else if self.water.is_none() {
            self.water = Some(water_levels(fields, chunk));
        }
    }
}

/// The columns within `reach` of a column of `m`, along the axes and, if `diagonals`, along the
/// diagonals, over the 3 x 3 chunks around it: `[dz + 1][dx + 1]`.
fn dilate(m: &ColumnMask, reach: usize, diagonals: bool) -> [[ColumnMask; 3]; 3] {
    // Rows of the three chunks side by side: bit `x + 32`.
    let mut wide = [0u128; 3 * N];
    for (z, &row) in m.0.iter().enumerate().filter(|(_, r)| **r != 0) {
        let bits = u128::from(row) << N;
        let at = z + N;
        for k in 1..=reach {
            let sides = bits << k | bits >> k;
            wide[at] |= sides;
            let along = if diagonals { bits | sides } else { bits };
            wide[at - k] |= along;
            wide[at + k] |= along;
        }
        wide[at] |= bits;
    }
    let mut out = [[ColumnMask::EMPTY; 3]; 3];
    for (z, bits) in wide.iter().enumerate() {
        for (dx, mask) in out[z / N].iter_mut().enumerate() {
            mask.0[z % N] = (bits >> (N * dx)) as u32;
        }
    }
    out
}

/// The records of every loaded chunk that was scanned at least once.
#[derive(Default)]
pub(crate) struct ColumnTracker {
    /// Only looked up by position, never iterated.
    chunks: FxHashMap<ChunkPos, Box<ChunkColumns>>,
}

impl ColumnTracker {
    /// Takes the record of a chunk out to scan it (a new one asks for a full scan).
    pub(crate) fn check_out(&mut self, chunk: ChunkPos) -> Box<ChunkColumns> {
        self.chunks.remove(&chunk).unwrap_or_default()
    }

    /// Puts the record of a chunk back after its scan.
    pub(crate) fn check_in(&mut self, chunk: ChunkPos, columns: Box<ChunkColumns>) {
        self.chunks.insert(chunk, columns);
    }

    /// Chunks remembered.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.chunks.len()
    }

    /// Marks the columns whose scan reads one of the edited voxels.
    pub(crate) fn note_edit(&mut self, props: &Props, chunk: ChunkPos, edit: &ChunkEdit) {
        if let Some(b) = &edit.material_changed {
            let opened = if props.air_is_only_gas() {
                &edit.opened_columns
            } else {
                &edit.material_columns
            };
            self.mark(props, chunk, b, &edit.material_columns, opened);
        }
    }

    /// A chunk was streamed in or out: its record is void, and every column that reads it dirty.
    pub(crate) fn note_replaced(&mut self, props: &Props, chunk: ChunkPos) {
        self.chunks.remove(&chunk);
        let all = &ColumnMask::FULL;
        self.mark(props, chunk, &EditBox::FULL, all, all);
    }

    /// Marks the columns whose scan depends on a changed voxel: `columns` hold the changes, within
    /// the heights of `b`, and `opened` those of them where a cell became gas.
    pub(crate) fn mark(
        &mut self,
        props: &Props,
        chunk: ChunkPos,
        b: &EditBox,
        columns: &ColumnMask,
        opened: &ColumnMask,
    ) {
        if self.chunks.is_empty() {
            return;
        }
        let (y0, y1) = (i32::from(b.min[1]), i32::from(b.max[1]));
        let level = |y: i32| y.div_euclid(CHUNK_SIZE);
        let top = level(y1 + props.max_allowed_drop().max(SLIP_LOOK_UP_CELLS));
        let slip = dilate(columns, SLOPE_STENCIL_CELLS as usize, false);
        let mut slope = dilate(opened, REACH_CELLS, true);
        for (a, b) in slope.iter_mut().flatten().zip(slip.iter().flatten()) {
            a.union_with(b);
        }
        let at = |dx: i32, dy: i32, dz: i32| {
            ChunkPos::new(chunk.0.x + dx, chunk.0.y + dy, chunk.0.z + dz)
        };
        for dy in level(y0 - SLIP_LOOK_UP_CELLS)..=top {
            // Lower voxels do not test slopes up here, they only look for the surface.
            let near = if dy < 0 { &slip } else { &slope };
            for (dz, (row, slip)) in (-1..).zip(near.iter().zip(&slip)) {
                for (dx, (mask, slip)) in (-1..).zip(row.iter().zip(slip)) {
                    if !mask.is_empty()
                        && let Some(c) = self.chunks.get_mut(&at(dx, dy, dz))
                    {
                        c.dirty.union_with(mask);
                        c.slip_dirty.union_with(slip);
                    }
                }
            }
        }
        for dy in top + 1..=SUPPORT_CHUNKS {
            if let Some(c) = self.chunks.get_mut(&at(0, dy, 0)) {
                c.dirty.union_with(columns);
            }
        }
        let (mut rows, mut cols) = (0u32, 0u32);
        for (z, &row) in columns.0.iter().enumerate() {
            rows |= u32::from(row != 0) << z;
            cols |= row;
        }
        for (dx, dz) in CROSS {
            for dy in 0..=level(y1 + MAX_FACE_DROP_CELLS) {
                if let Some(c) = self.chunks.get_mut(&at(dx, dy, dz))
                    && !c.steep.is_empty()
                {
                    if dz == 0 {
                        c.face_rows |= rows;
                    }
                    if dx == 0 {
                        c.face_cols |= cols;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)] // test helpers, not `#[test]` functions
    use super::*;
    use crate::{Granular, GranularHandle};
    use cw_core::coords::VoxelPos;
    use cw_core::glam::Vec3;
    use cw_core::ids::MaterialId;
    use cw_data::MaterialRegistry;
    use cw_sim::{RootCohesion, Sim, SimEvent, SoilMoisture};
    use cw_voxel::{Voxel, VoxelBounds, VoxelWorld};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Moisture, water and roots that differ from cell to cell and change with the time.
    struct Weather(AtomicU32);

    impl Weather {
        fn noise(x: i32, z: i32, salt: u64) -> f32 {
            let h = crate::mix(
                crate::mix(salt, x.div_euclid(CELL_VOXELS) as u64),
                z.div_euclid(CELL_VOXELS) as u64,
            );
            (h >> 40) as f32 / (1u64 << 24) as f32
        }

        fn time(&self) -> f32 {
            self.0.load(Ordering::Relaxed) as f32
        }
    }

    impl SoilMoisture for Weather {
        fn saturation_at_voxel(&self, x: i32, z: i32) -> Option<f32> {
            let s = 0.4 + 0.004 * self.time() * Self::noise(x, z, 1);
            Some((s.min(1.0) * 255.0).floor() / 255.0)
        }

        fn water_surface_at_voxel(&self, x: i32, z: i32) -> Option<f32> {
            let level = 7.0 + 5.0 * (0.07 * self.time()).sin() + 0.3 * Self::noise(x, z, 2);
            (x >= 24).then_some(level)
        }
    }

    impl RootCohesion for Weather {
        fn cohesion_pa_at_voxel(&self, x: i32, z: i32) -> f32 {
            4000.0 * Self::noise(x, z, 3) * (1.0 - (0.01 * self.time()).floor() * 0.25).max(0.0)
        }

        fn root_depth_m_at_voxel(&self, x: i32, z: i32) -> f32 {
            Self::noise(x, z, 4)
        }
    }

    struct Scene {
        world: VoxelWorld,
        sim: Sim,
        reg: MaterialRegistry,
        handle: GranularHandle,
        weather: Option<Arc<Weather>>,
    }

    impl Scene {
        /// Granite below y = 0 in a box of 6 x 6 chunks. `everything`: scan all columns always.
        fn new(everything: bool, weather: bool) -> Self {
            let reg = MaterialRegistry::load_bundled().expect("bundled materials");
            let mut world = VoxelWorld::new(VoxelBounds::new(
                VoxelPos::new(-96, -64, -96),
                VoxelPos::new(96, 128, 96),
            ));
            let granite = Voxel::from_material(reg.id_of("granite").expect("granite"));
            world.fill_box(
                VoxelPos::new(-96, -64, -96),
                VoxelPos::new(96, 0, 96),
                granite,
            );
            let mut granular = Granular::new();
            granular.scan_everything = everything;
            let handle = granular.handle();
            handle.grains();
            let weather = weather.then(|| Arc::new(Weather(AtomicU32::new(0))));
            if let Some(w) = &weather {
                handle.set_soil_moisture(w.clone());
                handle.set_root_cohesion(w.clone());
            }
            let mut sim = Sim::new(11);
            sim.add_subsystem(Box::new(granular), 1);
            Self {
                world,
                sim,
                reg,
                handle,
                weather,
            }
        }

        fn fill(&mut self, min: (i32, i32, i32), max: (i32, i32, i32), name: &str) {
            let v = Voxel::from_material(self.reg.id_of(name).expect("material"));
            self.world.fill_box(
                VoxelPos::new(min.0, min.1, min.2),
                VoxelPos::new(max.0, max.1, max.2),
                v,
            );
        }

        fn tick(&mut self) {
            if let Some(w) = &self.weather {
                w.0.fetch_add(1, Ordering::Relaxed);
            }
            self.sim.tick(&mut self.world, &self.reg);
        }

        fn hash(&self) -> u64 {
            self.sim.state_hash(&self.world)
        }

        /// Voxels per material, with the grains in flight.
        fn matter(&self) -> BTreeMap<MaterialId, u64> {
            let mut m = BTreeMap::new();
            for z in -96..96 {
                for y in 0..128 {
                    for x in -96..96 {
                        let v = self.world.get(VoxelPos::new(x, y, z));
                        if !v.is_air() {
                            *m.entry(v.material()).or_insert(0u64) += 1;
                        }
                    }
                }
            }
            for g in self.handle.grains().iter() {
                *m.entry(g.material).or_insert(0) += 1;
            }
            m
        }
    }

    /// Sand, layered soil cliffs, a pour, digging by hand and a chunk that streams out and in.
    /// Returns the hash after every tick, the slides and failures seen and the columns scanned.
    fn run(everything: bool, weather: bool, threads: usize) -> (Vec<u64>, u64, u64, u64) {
        let body = || {
            let mut s = Scene::new(everything, weather);
            s.fill((-40, 0, -40), (24, 9, 40), "loam");
            s.fill((-40, 9, -40), (20, 14, 40), "topsoil");
            s.fill((-40, 14, -10), (10, 30, 30), "loam");
            s.fill((30, 0, -20), (50, 20, 0), "sand");
            s.fill((52, 0, -20), (60, 3, 20), "water");
            let gravel = s.reg.id_of("gravel").expect("gravel");
            s.sim.emit(SimEvent::PourStream {
                x_mm: 5600,
                y_mm: 4000,
                z_mm: 400,
                material: gravel,
                rate_g_s: 200_000,
                duration_ticks: 60,
            });
            let (mut hashes, mut moved, mut failures, mut columns) = (Vec::new(), 0, 0, 0);
            let mut parked = None;
            let streamed = ChunkPos::new(1, 0, -1);
            for t in 0..220 {
                match t {
                    // Undercut the cliff, then scratch single voxels out of the ground.
                    40 => {
                        s.world
                            .edit_sphere(Vec3::new(1.0, 1.6, 0.4), 0.9, |_, _| Voxel::AIR);
                    }
                    60..90 => {
                        let p = VoxelPos::new(t * 7 % 50 - 30, 13, t * 13 % 60 - 30);
                        s.world.set(p, Voxel::AIR);
                    }
                    // While a chunk is gone its neighbours see air there.
                    100 => parked = s.world.remove_chunk(streamed),
                    130 => {
                        let chunk = parked.take().expect("was loaded");
                        s.world.insert_chunk(streamed, chunk);
                    }
                    _ => {}
                }
                s.tick();
                let st = s.handle.stats();
                moved += u64::from(st.moved_voxels);
                failures = st.wedge_failures_total;
                columns += u64::from(st.scanned_columns);
                hashes.push(s.hash());
            }
            (hashes, moved, failures, columns)
        };
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .expect("pool")
            .install(body)
    }

    #[test]
    fn scanning_the_changed_columns_equals_scanning_everything_on_any_thread_count() {
        for weather in [false, true] {
            let (all, moved, failures, scanned) = run(true, weather, 8);
            assert!(moved > 500 && failures > 0, "{moved} slides, {failures}");
            for threads in [1, 5] {
                let (some, moved2, failures2, fewer) = run(false, weather, threads);
                let first = all.iter().zip(&some).position(|(a, b)| a != b);
                assert_eq!(first, None, "weather {weather}: differs from this tick on");
                assert_eq!((moved, failures), (moved2, failures2));
                assert!(
                    fewer < scanned,
                    "weather {weather}: {fewer} columns of {scanned}"
                );
                println!("weather {weather}: {fewer} columns of {scanned}");
            }
        }
    }

    #[test]
    fn a_settled_slope_scans_nothing_and_an_edit_only_what_reads_it() {
        let mut s = Scene::new(false, false);
        s.fill((-40, 0, -40), (40, 6, 40), "sand");
        s.fill((0, 6, 0), (12, 18, 12), "sand");
        let before = s.matter();
        for _ in 0..400 {
            s.tick();
        }
        assert!(s.sim.active().is_empty(), "the heap came to rest");
        let rest = s.hash();
        for _ in 0..20 {
            s.tick();
            assert_eq!(s.handle.stats().scanned_columns, 0);
        }
        assert_ne!(rest, 0);
        assert_eq!(before, s.matter(), "nothing lost");
        // One grain set down on the plain: of all the chunks it wakes, only the columns that read
        // it are scanned (8 rays of 10 columns, in the layer of chunks it lies in).
        s.fill((-16, 6, -16), (-15, 7, -15), "sand");
        s.tick();
        let st = s.handle.stats();
        assert!((1..=8).contains(&st.scanned_chunks), "{st:?}");
        assert!((1..=81).contains(&st.scanned_columns), "{st:?}");
        s.tick();
        assert_eq!(s.handle.stats().scanned_columns, 0);
    }

    #[test]
    fn an_edit_wakes_the_neighbour_it_borders_and_no_other() {
        let mut s = Scene::new(false, false);
        s.fill((-96, 0, -96), (96, 6, 96), "sand");
        for _ in 0..40 {
            s.tick();
        }
        assert!(s.sim.active().is_empty());
        // Two edits at opposite corners of one chunk: their box covers all of it, they do not.
        s.fill((1, 6, 1), (2, 7, 2), "sand");
        s.fill((30, 6, 30), (31, 7, 31), "sand");
        s.tick();
        let awake = |x: i32, z: i32| s.sim.active().contains(ChunkPos::new(x, 0, z));
        assert!(awake(0, 0) && awake(-1, 0) && awake(-1, -1) && awake(1, 1) && awake(0, 1));
        assert!(!awake(-1, 1) && !awake(1, -1), "the far corners sleep on");
    }

    #[test]
    fn dilation_reaches_exactly_the_rays() {
        let mut m = ColumnMask::EMPTY;
        m.insert(3, 30);
        let d = dilate(&m, 10, true);
        let at = |x: i32, z: i32| {
            let (cx, cz) = (x.div_euclid(32) + 1, z.div_euclid(32) + 1);
            d[cz as usize][cx as usize]
                .contains(x.rem_euclid(32) as usize, z.rem_euclid(32) as usize)
        };
        for z in 0..64 {
            for x in -32..64 {
                let (dx, dz) = ((x - 3i32).abs(), (z - 30i32).abs());
                let ray = dx.max(dz) <= 10 && (dx == 0 || dz == 0 || dx == dz);
                assert_eq!(at(x, z), ray, "({x}, {z})");
            }
        }
    }

    #[test]
    fn records_go_with_their_chunks() {
        let mut t = ColumnTracker::default();
        let reg = MaterialRegistry::load_bundled().expect("bundled materials");
        let props = Props::new(&reg);
        let (a, b) = (ChunkPos::new(0, 0, 0), ChunkPos::new(1, 0, 0));
        for c in [a, b] {
            let mut r = t.check_out(c);
            assert_eq!(r.take(&Fields::default(), c), ColumnMask::FULL);
            t.check_in(c, r);
        }
        t.note_replaced(&props, a);
        assert_eq!(t.len(), 1);
        let near = t.check_out(b).take(&Fields::default(), b);
        assert!(near.contains(9, 5) && !near.contains(10, 5), "within reach");
    }
}
