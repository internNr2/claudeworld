//! Procedural ruins: data-driven structures (`structures.ron`) stamped into the terrain.
//!
//! The world is cut into macro cells of [`STRUCTURE_CELL_M`]; a hash of the seed and the cell
//! decides whether it holds a site, of which rule and where. The site keeps a margin to the cell
//! border, so a chunk column (which lies in exactly one cell) has at most one structure to look at.
//! The cell tries a few hashed spots and builds on the first whose ground is dry and level enough.
//! Placement asks only the generated ground surface, never voxels, and every stamped voxel is a pure
//! function of the site, its position and the ground height of its own column: every chunk a ruin
//! overlaps stamps its part of the same ruin, in any order and on any thread.
//!
//! **Pinned structures** stand at places the data names. They are surveyed once, when the
//! generator is built, and indexed by the macro cells they reach, so a chunk still looks at one
//! cell. They are built on any dry ground, however steep: the footing follows the slope down, and
//! steps lead up to a doorway above the ground. Hashed sites keep clear of them. Of several
//! structures near a column only the nearest shapes it.
//!
//! **Nothing floats.** A footing runs from the floor down into the ground of every column. Walls
//! are height fields whose broken tops only shorten a column; the masonry over an opening stands
//! only while both jambs carry it; the roof slab reaches inward from unbroken wall; and wall faces are
//! chipped only where the layer behind them holds what remains.
//!
//! Heights inside a structure are *rises*: voxels above the floor row, whose rise is 0.

use crate::error::WorldgenError;
use crate::noise::{Fractal, simplex, stream};
use cw_core::consts::{CHUNK_SIZE, VOXEL_SIZE_M};
use cw_core::coords::ChunkPos;
use cw_core::rng::derive_seed;
use cw_data::{
    MaterialRegistry, ResolvedPinned, STRUCTURE_CELL_M, StructureKind, StructureRegistry,
};
use cw_voxel::Voxel;
use fastnoise_lite::FastNoiseLite;
use rayon::prelude::*;
use std::collections::HashMap;
use std::ops::{Range, RangeInclusive};
use std::sync::{Arc, Mutex, PoisonError};

/// Stream tags of the hashes that place and shape the structures.
const SITE_TAG: u64 = 0x7275_696E_0001;
const RUBBLE_TAG: u64 = 0x7275_696E_0002;
const PILLAR_TAG: u64 = 0x7275_696E_0003;
const PINNED_TAG: u64 = 0x7275_696E_0004;

/// Edge of a macro cell in voxels.
const CELL_VOXELS: i32 = (STRUCTURE_CELL_M / VOXEL_SIZE_M + 0.5) as i32;
/// Distance kept between a footprint and the border of its cell, voxels (more than the rubble).
const CELL_MARGIN: i32 = 32;
/// Wall thickness, voxels.
const WALL: i32 = 4;
/// Thickness of the floor slab, voxels.
const FLOOR_SLAB: i32 = 2;
/// Voxels a wall footing reaches into the ground.
const EMBED: i32 = 4;
/// Thickness of the roof slab, voxels.
const ROOF_SLAB: i32 = 3;
/// Farthest a roof slab reaches in from its wall, voxels: wide halls are open in the middle.
const ROOF_REACH: i32 = 46;
/// The same for a pinned structure, whose long straight walls brace the slab less.
const PINNED_ROOF_REACH: i32 = 24;
/// Wall height that survives any decay, voxels.
const MIN_STUB: i32 = 2;
/// Masonry an opening needs above it to stay closed at the top, voxels.
const LINTEL: i32 = 3;
/// Width and clear height of a doorway, voxels.
const DOOR_WIDTH: i32 = 11;
const DOOR_HEIGHT: i32 = 21;
/// Length of the levelled approach in front of the doorway, voxels.
const APPROACH: i32 = 8;
/// Height of a storey, voxels.
const STOREY: i32 = 28;
/// Edge of the masonry blocks a wall breaks along, voxels.
const BLOCK: i32 = 2;
/// How far rubble lies from the walls, voxels.
const RUBBLE_REACH: i32 = 12;
/// [`RUBBLE_REACH`] in metres.
pub(crate) const RUBBLE_REACH_M: f32 = RUBBLE_REACH as f32 * VOXEL_SIZE_M;
/// Highest rubble, voxels.
const RUBBLE_MAX: i32 = 3;
/// Edge of a rubble cell (at most one block each), voxels.
const RUBBLE_CELL: i32 = 5;
/// Tallest plant cover standing on the ground that a structure clears, voxels.
const COVER_MAX: i32 = 2;
/// Deepest footing a site may need above the ground, m.
const MAX_FOOTING_M: f32 = 3.0;
/// Deepest cut into the ground a site may need, m.
const MAX_CUT_M: f32 = 1.5;
/// Height the ground of a site keeps above any water, m.
const WATER_CLEARANCE_M: f32 = 0.3;
/// Width of the strip around the footprint that the terrain checks cover, voxels.
const SURVEY_BORDER: i32 = 10;
/// Largest distance between the points of the terrain survey, voxels.
const SURVEY_STEP: i32 = 15;
/// Distance of pillar centres from the platform edge and between each other, voxels.
const PILLAR_INSET: i32 = 5;
const PILLAR_SPACING: i32 = 24;
/// Spots a cell tries, in order, until one is buildable. Level dry ground is rare in the hills: a
/// single try would lose nearly every site.
const SPOTS: u64 = 16;

/// The ground at a point, as the placement of structures sees it.
pub(crate) struct GroundSample {
    pub height_m: f32,
    /// Plan slope (rise over run).
    pub slope: f32,
    /// Whether the point lies on a terraced cliff or cut bank.
    pub cliff: bool,
    pub water_level_m: Option<f32>,
}

/// One generated column of the chunk that is stamped.
#[derive(Clone, Copy)]
pub(crate) struct GroundColumn {
    /// Highest solid voxel index (global).
    pub top_j: i32,
    /// Whether water stands on the column.
    pub wet: bool,
}

/// A hole in a wall: local side, extent along the side and rises.
#[derive(Clone, Debug, PartialEq)]
struct Opening {
    side: u8,
    along: Range<i32>,
    rise: Range<i32>,
    /// Whether the masonry above it still stands; otherwise it is open to the sky.
    lintel: bool,
}

/// One placed structure.
#[derive(Clone, Debug, PartialEq)]
pub struct StructureSite {
    /// Index of the rule in `structures.ron` (file order), none for a pinned structure.
    pub rule: Option<usize>,
    /// The architecture.
    pub kind: StructureKind,
    /// Voxel column `(x, z)` of the lowest corner of the footprint.
    pub min_xz: (i32, i32),
    /// Extent of the footprint in voxels `(x, z)`.
    pub size_xz: (i32, i32),
    /// Voxel row of the floor surface: the floor is solid at this row and open above it.
    pub floor_j: i32,
    /// Intact height of the walls or pillars above [`Self::floor_j`], voxels.
    pub height_voxels: i32,
    /// Voxel column `(x, z)` in the middle of the doorway, if the kind has one.
    pub entrance_xz: Option<(i32, i32)>,
    /// Fraction of the upper walls and roof that is broken away.
    decay: f32,
    wall: Voxel,
    floor: Voxel,
    seed: u64,
    /// Side the entrance faces: 0 = -z, 1 = +z, 2 = -x, 3 = +x.
    facing: u8,
    openings: Vec<Opening>,
    /// Inner cross wall of a foundation: its local `v` and the gap in it along `u`.
    divider: Option<(i32, Range<i32>)>,
}

impl StructureSite {
    /// Thickness of the walls in voxels: the interior is the footprint without this border.
    pub const WALL_VOXELS: i32 = WALL;

    /// Whether voxel column `(x, z)` is in the footprint.
    pub fn contains_xz(&self, x: i32, z: i32) -> bool {
        self.outside_by(x, z) == 0
    }

    /// Chebyshev distance of a column from the footprint, voxels (0 inside).
    fn outside_by(&self, x: i32, z: i32) -> i32 {
        rect_distance(self.min_xz, self.size_xz, (x, x), (z, z))
    }

    /// Extent along the entrance side and away from it.
    fn local_size(&self) -> (i32, i32) {
        if self.facing < 2 {
            self.size_xz
        } else {
            (self.size_xz.1, self.size_xz.0)
        }
    }

    /// Local position of a column: `u` along the entrance side, `v` inward from it.
    fn to_local(&self, x: i32, z: i32) -> (i32, i32) {
        let (dx, dz) = (x - self.min_xz.0, z - self.min_xz.1);
        match self.facing {
            0 => (dx, dz),
            1 => (dx, self.size_xz.1 - 1 - dz),
            2 => (dz, dx),
            _ => (dz, self.size_xz.0 - 1 - dx),
        }
    }

    /// Inverse of [`Self::to_local`].
    fn to_world(&self, u: i32, v: i32) -> (i32, i32) {
        let (dx, dz) = match self.facing {
            0 => (u, v),
            1 => (u, self.size_xz.1 - 1 - v),
            2 => (v, u),
            _ => (self.size_xz.0 - 1 - v, u),
        };
        (self.min_xz.0 + dx, self.min_xz.1 + dz)
    }

    /// Distances of a local column from the nearer edge along `u` and along `v`.
    fn edges(&self, (u, v): (i32, i32)) -> (i32, i32) {
        let (lu, lv) = self.local_size();
        (u.min(lu - 1 - u), v.min(lv - 1 - v))
    }

    /// Whether the local column belongs to the opening.
    fn in_opening(&self, o: &Opening, (u, v): (i32, i32)) -> bool {
        let (lu, lv) = self.local_size();
        let (along, depth) = match o.side {
            0 => (u, v),
            1 => (u, lv - 1 - v),
            2 => (v, u),
            _ => (v, lu - 1 - u),
        };
        (0..WALL).contains(&depth) && o.along.contains(&along)
    }

    /// Highest row the structure can reach in a chunk whose highest ground row is `ground_j`.
    pub(crate) fn top_j(&self, ground_j: i32) -> i32 {
        (self.floor_j + self.height_voxels).max(ground_j.saturating_add(RUBBLE_MAX))
    }
}

/// Chebyshev gap between a footprint and a range of columns (0 if they overlap).
fn rect_distance(min: (i32, i32), size: (i32, i32), x: (i32, i32), z: (i32, i32)) -> i32 {
    let gap = |min: i32, len: i32, (lo, hi): (i32, i32)| (min - hi).max(lo - (min + len - 1));
    gap(min.0, size.0, x).max(gap(min.1, size.1, z)).max(0)
}

/// Maps a hash to `[0, 1)`.
fn unit(h: u64) -> f32 {
    ((h >> 11) as f64 / (1u64 << 53) as f64) as f32
}

/// Highest solid row of ground of height `h_m` (as the column generator rounds it).
fn top_row(h_m: f32) -> i32 {
    (h_m / VOXEL_SIZE_M - 0.5).floor() as i32
}

/// Voxel index to the metre position of its centre.
fn centre_m(i: i32) -> f32 {
    (i as f32 + 0.5) * VOXEL_SIZE_M
}

/// Fraction of a wall that is lost where the noise is `n` (`0..=1`): `decay` is roughly the share
/// of the wall length that is damaged at all. Never decreases with `decay`.
fn damage(n: f32, decay: f32) -> f32 {
    ((n + decay - 1.0) * 1.5).clamp(0.0, 1.0)
}

/// A rule resolved to voxels.
struct RuleRt {
    kind: StructureKind,
    /// Upper end of the rule's share of the site roll.
    cumulative: f32,
    wall: Voxel,
    floor: Voxel,
    footprint_m: (f32, f32),
    height_m: (f32, f32),
    decay: f32,
    max_slope: f32,
}

/// What the hash of a cell asks for, at one of the spots it tries.
struct Candidate {
    rule: usize,
    min_xz: (i32, i32),
    size_xz: (i32, i32),
    height_voxels: i32,
    seed: u64,
}

/// The structure (or none) of each macro cell that was surveyed.
type SurveyedCells = HashMap<(i32, i32), Option<Arc<StructureSite>>>;

/// The ground under and around a footprint.
struct Survey {
    lo_m: f32,
    hi_m: f32,
}

/// The pinned structures that are built.
#[derive(Default)]
struct PinnedSites {
    /// In file order.
    sites: Vec<Arc<StructureSite>>,
    /// Positions in `sites` by every macro cell the footprint or its rubble reaches, ascending.
    /// Only looked up, never iterated.
    by_cell: HashMap<(i32, i32), Vec<usize>>,
    /// The most any of them rises above the lowest ground it stands on, m.
    max_rise_m: f32,
}

/// The structure rules of a world, ready to place and stamp.
pub(crate) struct Structures {
    seed: u64,
    rules: Vec<RuleRt>,
    pinned_data: Vec<ResolvedPinned>,
    pinned_masonry: Vec<(Voxel, Voxel)>,
    pinned: PinnedSites,
    decay_noise: FastNoiseLite,
    chip_noise: FastNoiseLite,
    /// The surveyed cells among those whose hash asks for a site (at most the cells of the
    /// world). A pure function of the cell, so a hit or a miss never changes a voxel.
    surveyed: Mutex<SurveyedCells>,
}

/// The voxel of a structure material. Wood carries the placed mark: the smooth renderer leaves
/// unmarked wood to its instanced trees.
fn masonry(registry: &MaterialRegistry, id: cw_core::ids::MaterialId) -> Voxel {
    let wood = registry
        .get(id)
        .is_some_and(|m| m.tags.iter().any(|t| t == "wood"));
    if wood {
        Voxel::placed(id)
    } else {
        Voxel::from_material(id)
    }
}

impl Structures {
    /// Resolves the rules of `data`; a disabled registry places nothing. The pinned structures
    /// appear with [`Self::set_pinned`].
    pub(crate) fn new(
        seed: u64,
        data: &StructureRegistry,
        registry: &MaterialRegistry,
    ) -> Result<Self, WorldgenError> {
        let resolved = data.resolve(registry)?;
        let mut pinned_data = data.resolve_pinned(registry)?;
        if !data.enabled {
            pinned_data.clear();
        }
        let pinned_masonry = (pinned_data.iter())
            .map(|p| (masonry(registry, p.wall), masonry(registry, p.floor)))
            .collect();
        let cell_km2 = STRUCTURE_CELL_M * STRUCTURE_CELL_M * 1.0e-6;
        let mut cumulative = 0.0;
        let rules = if data.enabled { resolved } else { Vec::new() }
            .into_iter()
            .map(|r| {
                cumulative += r.rule.density_per_km2 * cell_km2;
                RuleRt {
                    kind: r.rule.kind,
                    cumulative,
                    wall: masonry(registry, r.wall),
                    floor: masonry(registry, r.floor),
                    footprint_m: r.rule.footprint_m,
                    height_m: r.rule.height_m,
                    decay: r.rule.decay,
                    max_slope: r.rule.max_slope_deg.to_radians().tan(),
                }
            })
            .collect();
        Ok(Self {
            seed,
            rules,
            pinned_data,
            pinned_masonry,
            pinned: PinnedSites::default(),
            decay_noise: simplex(seed, stream::STRUCTURE_DECAY, 0.35, Fractal::Fbm, 2),
            chip_noise: simplex(seed, stream::STRUCTURE_CHIPS, 1.3, Fractal::None, 1),
            surveyed: Mutex::default(),
        })
    }

    /// The most any structure rises above the ground around it, m (0 without rules).
    pub(crate) fn max_rise_m(&self) -> f32 {
        self.rules
            .iter()
            .map(|r| r.height_m.1 + MAX_FOOTING_M)
            .fold(self.pinned.max_rise_m, f32::max)
    }

    /// Surveys and builds the pinned structures of a world of `size_xz` voxels, in file order.
    /// Those that do not lie inside the world on dry ground are left out.
    pub(crate) fn build_pinned(
        &self,
        size_xz: (i32, i32),
        ground: impl Fn(f32, f32) -> GroundSample + Sync,
    ) -> Vec<(StructureSite, f32)> {
        let built: Vec<_> = (0..self.pinned_data.len())
            .into_par_iter()
            .filter_map(|i| self.pinned_site(i, size_xz, &ground))
            .collect();
        let left_out = self.pinned_data.len() - built.len();
        if left_out > 0 {
            tracing::warn!(
                left_out,
                built = built.len(),
                "pinned structures in water or outside the world are left out"
            );
        }
        built
    }

    /// Puts up what [`Self::build_pinned`] returned: each site with its rise above its lowest
    /// ground.
    pub(crate) fn set_pinned(&mut self, built: Vec<(StructureSite, f32)>) {
        let mut pinned = PinnedSites::default();
        for (i, (site, rise_m)) in built.into_iter().enumerate() {
            let (xs, zs) = reached_cells(&site);
            for cz in zs {
                for cx in xs.clone() {
                    pinned.by_cell.entry((cx, cz)).or_default().push(i);
                }
            }
            pinned.max_rise_m = pinned.max_rise_m.max(rise_m);
            pinned.sites.push(Arc::new(site));
        }
        self.pinned = pinned;
        // The hashed sites keep clear of the pinned ones.
        self.surveyed = Mutex::default();
    }

    /// The pinned structures that reach macro cell `cell`, in file order.
    fn pinned_in_cell(&self, cell: (i32, i32)) -> impl Iterator<Item = &Arc<StructureSite>> {
        let indices = self
            .pinned
            .by_cell
            .get(&cell)
            .map_or(&[][..], Vec::as_slice);
        indices.iter().map(|&i| &self.pinned.sites[i])
    }

    /// Builds pinned structure number `i`, with its rise above its lowest ground in m.
    fn pinned_site(
        &self,
        i: usize,
        size_xz: (i32, i32),
        ground: &impl Fn(f32, f32) -> GroundSample,
    ) -> Option<(StructureSite, f32)> {
        let p = &self.pinned_data[i].pinned;
        let voxels = |m: f32| (m / VOXEL_SIZE_M).round() as i32;
        let footprint = (voxels(p.width_m), voxels(p.depth_m));
        let min_xz = (
            voxels(p.x_m) - footprint.0 / 2,
            voxels(p.z_m) - footprint.1 / 2,
        );
        let inside = |min: i32, len: i32, world: i32| {
            min >= SURVEY_BORDER && min + len + SURVEY_BORDER <= world
        };
        if !inside(min_xz.0, footprint.0, size_xz.0) || !inside(min_xz.1, footprint.1, size_xz.1) {
            return None;
        }
        let survey = survey(min_xz, footprint, ground, |_| true)?;
        let (wall, floor) = self.pinned_masonry[i];
        let mut site = StructureSite {
            rule: None,
            kind: p.kind,
            min_xz,
            size_xz: footprint,
            floor_j: 0,
            height_voxels: voxels(p.height_m),
            entrance_xz: None,
            decay: p.decay,
            wall,
            floor,
            // The place alone, so that editing the list changes no other ruin.
            seed: derive_seed(self.seed, &[PINNED_TAG, min_xz.0 as u64, min_xz.1 as u64]),
            facing: 0,
            openings: Vec::new(),
            divider: None,
        };
        // Not deeper in the hill than any other ruin; the doorway then may lie above the ground
        // before it, and gets steps.
        let floor_m = turn_to_high_side(&mut site, &survey, ground).max(survey.hi_m - MAX_CUT_M);
        self.finish(&mut site, floor_m);
        let top_m = (site.floor_j + site.height_voxels + 1) as f32 * VOXEL_SIZE_M;
        Some((site, top_m - survey.lo_m))
    }

    /// Sets the floor at the ground height `floor_m` and cuts the openings.
    fn finish(&self, site: &mut StructureSite, floor_m: f32) {
        site.floor_j = top_row(floor_m);
        if site.kind != StructureKind::BrokenPillars {
            self.cut_openings(site);
        }
    }

    /// The site the hash of macro cell `(cx, cz)` asks for, at spot number `spot`.
    fn candidate(&self, cx: i32, cz: i32, spot: u64) -> Option<Candidate> {
        let seed = derive_seed(self.seed, &[SITE_TAG, cx as u64, cz as u64]);
        let roll = unit(seed);
        let rule = self.rules.iter().position(|r| roll < r.cumulative)?;
        let rt = &self.rules[rule];
        let u = |k: u64| unit(derive_seed(seed, &[k]));
        let voxels =
            |(lo, hi): (f32, f32), t: f32| ((lo + (hi - lo) * t) / VOXEL_SIZE_M).round() as i32;
        let size_xz = (voxels(rt.footprint_m, u(1)), voxels(rt.footprint_m, u(2)));
        let place = |cell: i32, len: i32, t: f32| {
            let free = CELL_VOXELS - 2 * CELL_MARGIN - len;
            cell * CELL_VOXELS + CELL_MARGIN + (t * free as f32) as i32
        };
        Some(Candidate {
            rule,
            min_xz: (
                place(cx, size_xz.0, u(16 + 2 * spot)),
                place(cz, size_xz.1, u(17 + 2 * spot)),
            ),
            size_xz,
            height_voxels: voxels(rt.height_m, u(5)),
            seed,
        })
    }

    /// Surveys the ground under a candidate and builds the site, unless the ground is wet, too
    /// steep, too uneven, a cliff or taken by a pinned structure.
    fn site(
        &self,
        c: &Candidate,
        ground: &impl Fn(f32, f32) -> GroundSample,
    ) -> Option<StructureSite> {
        let rt = &self.rules[c.rule];
        // The candidate and its rubble lie in one macro cell.
        let (x, z) = c.min_xz;
        let cell = (x.div_euclid(CELL_VOXELS), z.div_euclid(CELL_VOXELS));
        let (xs, zs) = ((x, x + c.size_xz.0 - 1), (z, z + c.size_xz.1 - 1));
        if self
            .pinned_in_cell(cell)
            .any(|p| rect_distance(p.min_xz, p.size_xz, xs, zs) <= 2 * RUBBLE_REACH)
        {
            return None;
        }
        let survey = survey(c.min_xz, c.size_xz, ground, |g| {
            !g.cliff && g.slope <= rt.max_slope
        })?;
        let mut site = StructureSite {
            rule: Some(c.rule),
            kind: rt.kind,
            min_xz: c.min_xz,
            size_xz: c.size_xz,
            floor_j: 0,
            height_voxels: c.height_voxels,
            entrance_xz: None,
            decay: rt.decay,
            wall: rt.wall,
            floor: rt.floor,
            seed: c.seed,
            facing: 0,
            openings: Vec::new(),
            divider: None,
        };
        let floor_m = turn_to_high_side(&mut site, &survey, ground);
        if floor_m - survey.lo_m > MAX_FOOTING_M || survey.hi_m - floor_m > MAX_CUT_M {
            return None;
        }
        self.finish(&mut site, floor_m);
        Some(site)
    }

    /// Adds the doorway and the windows of a walled site, and the cross wall of a foundation.
    fn cut_openings(&self, site: &mut StructureSite) {
        let (lu, lv) = site.local_size();
        let centred = |mid: i32, width: i32| mid - width / 2..mid - width / 2 + width;
        let mut holes = vec![(0u8, centred(lu / 2, DOOR_WIDTH), 1..1 + DOOR_HEIGHT)];
        site.entrance_xz = Some(site.to_world(lu / 2, WALL / 2));
        let side_len = |side: u8| if side < 2 { lu } else { lv };
        match site.kind {
            StructureKind::BunkerShell => {
                // The ground floor, and every storey above it whose windows leave a lintel.
                let storeys =
                    (0..).take_while(|s| *s == 0 || s * STOREY + 17 + LINTEL <= site.height_voxels);
                for storey in storeys {
                    for side in u8::from(storey == 0)..4 {
                        let len = side_len(side);
                        let n = if len >= 60 { (len / 40).max(2) } else { 1 };
                        for k in 0..n {
                            let mid = len * (2 * k + 1) / (2 * n);
                            let sill = storey * STOREY + 12;
                            holes.push((side, centred(mid, 9), sill..sill + 6));
                        }
                    }
                }
            }
            StructureKind::Watchtower => {
                for storey in 0..site.height_voxels / STOREY + 1 {
                    // The doorway takes the place of the lowest window of its side.
                    for side in u8::from(storey == 0)..4 {
                        let sill = storey * STOREY + 12;
                        holes.push((side, centred(side_len(side) / 2, 5), sill..sill + 10));
                    }
                }
            }
            StructureKind::Foundation if lv >= 45 => {
                let gap = WALL + 4 + (unit(derive_seed(site.seed, &[6])) * 8.0) as i32;
                site.divider = Some((lv * 3 / 5, gap..gap + DOOR_WIDTH));
            }
            StructureKind::Foundation | StructureKind::BrokenPillars => {}
        }
        for (side, along, rise) in holes {
            let mut hole = Opening {
                side,
                along,
                rise,
                lintel: true,
            };
            hole.lintel = self.carries_lintel(site, &hole);
            site.openings.push(hole);
        }
    }

    /// Whether the wall over an opening and beside it is high enough to span it.
    fn carries_lintel(&self, site: &StructureSite, o: &Opening) -> bool {
        let (lu, lv) = site.local_size();
        (o.along.start - 2..o.along.end + 2).all(|a| {
            (0..WALL).all(|d| {
                let at = match o.side {
                    0 => (a, d),
                    1 => (a, lv - 1 - d),
                    2 => (d, a),
                    _ => (lu - 1 - d, a),
                };
                self.wall_rise(site, at) >= o.rise.end - 1 + LINTEL
            })
        })
    }

    /// Decay noise in `0..=1` of the masonry block at a local column.
    fn decay_at(&self, site: &StructureSite, (u, v): (i32, i32)) -> f32 {
        let (x, z) = site.to_world(u, v);
        let block = |i: i32| (i.div_euclid(BLOCK) * BLOCK) as f32 * VOXEL_SIZE_M;
        (0.5 + 0.8 * self.decay_noise.get_noise_2d(block(x), block(z))).clamp(0.0, 1.0)
    }

    /// Rise of the broken top of the wall at a local column, openings not considered. Corners
    /// brace each other and stand longer.
    fn wall_rise(&self, site: &StructureSite, at: (i32, i32)) -> i32 {
        let (eu, ev) = site.edges(at);
        let corner = 1.0 - (eu.max(ev) as f32 / 15.0).min(1.0);
        let lost = damage(self.decay_at(site, at) - 0.2 * corner, site.decay);
        ((site.height_voxels as f32 * (1.0 - lost)).round() as i32).max(MIN_STUB)
    }

    /// Rise up to which the wall column at `at` is standing: [`Self::wall_rise`], cut at the
    /// sill of an opening that has lost its lintel.
    fn standing_rise(&self, site: &StructureSite, at: (i32, i32)) -> i32 {
        site.openings
            .iter()
            .filter(|o| !o.lintel && site.in_opening(o, at))
            .map(|o| o.rise.start - 1)
            .fold(self.wall_rise(site, at), i32::min)
    }

    /// Whether the roof slab still covers an interior column. It reaches inward from the nearest
    /// wall, if that stands to its full height, by a span that shrinks with decay: every roof
    /// voxel is joined to its wall by the voxels between them.
    fn roofed(&self, site: &StructureSite, (u, v): (i32, i32)) -> bool {
        if site.kind != StructureKind::BunkerShell {
            return false;
        }
        let (lu, lv) = site.local_size();
        let (eu, ev) = site.edges((u, v));
        let wall_side = |i: i32, len: i32| if i < len / 2 { WALL - 1 } else { len - WALL };
        let (wall, reach) = if eu <= ev {
            ((wall_side(u, lu), v), eu - WALL)
        } else {
            ((u, wall_side(v, lv)), ev - WALL)
        };
        let most = if site.rule.is_some() {
            ROOF_REACH
        } else {
            PINNED_ROOF_REACH
        };
        let half = (lu.min(lv) / 2 - WALL).min(most) as f32;
        let span = half * (1.0 - site.decay * (0.3 + 1.2 * self.decay_at(site, wall)));
        reach as f32 <= span && self.standing_rise(site, wall) >= site.height_voxels
    }

    /// Whether the floor slab is worn through to the soil at a local column.
    fn floor_worn(&self, site: &StructureSite, (u, v): (i32, i32)) -> bool {
        let (x, z) = site.to_world(u, v);
        // Another part of the decay field, so holes do not follow the breaks of the walls.
        let n = self
            .decay_noise
            .get_noise_2d(centre_m(x) + 517.0, centre_m(z) - 311.0);
        (0.5 + 0.8 * n).min(1.0) > 1.0 - 0.5 * site.decay
    }

    /// Rise of the pillar standing on a local column (0 for none).
    fn pillar_rise(&self, site: &StructureSite, (u, v): (i32, i32)) -> i32 {
        let (lu, lv) = site.local_size();
        let (first, last) = (PILLAR_INSET, lu - 1 - PILLAR_INSET);
        let gaps = ((last - first) / PILLAR_SPACING).max(1);
        // The pillar nearest to the column along the row.
        let k = (((u - first) * gaps * 2 + (last - first)).div_euclid(2 * (last - first)))
            .clamp(0, gaps);
        let row = i32::from(v >= lv / 2);
        let cu = first + (last - first) * k / gaps;
        let cv = if row == 0 {
            PILLAR_INSET
        } else {
            lv - 1 - PILLAR_INSET
        };
        let (du, dv) = (u - cu, v - cv);
        if du * du + dv * dv > 7 {
            return 0;
        }
        let hash = derive_seed(site.seed, &[PILLAR_TAG, k as u64, row as u64]);
        let lost = damage(unit(hash), site.decay);
        let rise = (site.height_voxels as f32 * (1.0 - lost)).round() as i32;
        // A snapped pillar breaks at a slant.
        let slant = if lost > 0.0 { (du + 2) / 2 } else { 0 };
        (rise - slant).max(MIN_STUB)
    }

    /// Height of the rubble lying on a column in or around the footprint, voxels (0 for none).
    fn rubble(&self, site: &StructureSite, (x, z): (i32, i32), (u, v): (i32, i32)) -> i32 {
        let out = site.outside_by(x, z);
        if out > RUBBLE_REACH {
            return 0;
        }
        // The way through the door stays clear.
        let door_half = DOOR_WIDTH / 2 + 2;
        if site.entrance_xz.is_some()
            && v < WALL + 10
            && (u - site.local_size().0 / 2).abs() <= door_half
        {
            return 0;
        }
        let (cx, cz) = (x.div_euclid(RUBBLE_CELL), z.div_euclid(RUBBLE_CELL));
        let hash = derive_seed(site.seed, &[RUBBLE_TAG, cx as u64, cz as u64]);
        let chance = 0.6 * site.decay * (1.0 - out as f32 / (RUBBLE_REACH + 1) as f32);
        if unit(hash) >= chance {
            return 0;
        }
        // The low bits are independent of the ones that decided the roll.
        let len = |bits: u64| 2 + (bits % 3) as i32;
        let inside = x.rem_euclid(RUBBLE_CELL) < len(hash & 0xF)
            && z.rem_euclid(RUBBLE_CELL) < len(hash >> 4 & 0xF);
        if inside {
            1 + (hash >> 8 & 0xFF) as i32 % RUBBLE_MAX
        } else {
            0
        }
    }

    /// The structure of macro cell `cell`: at the first of its spots that is buildable.
    fn site_of_cell(
        &self,
        cell: (i32, i32),
        ground: &impl Fn(f32, f32) -> GroundSample,
    ) -> Option<Arc<StructureSite>> {
        let first = self.candidate(cell.0, cell.1, 0)?;
        let surveyed = || self.surveyed.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = surveyed().get(&cell) {
            return known.clone();
        }
        // Surveyed without the lock: two threads may do the same work and get the same site.
        let site = std::iter::once(first)
            .chain((1..SPOTS).filter_map(|k| self.candidate(cell.0, cell.1, k)))
            .find_map(|c| self.site(&c, ground))
            .map(Arc::new);
        surveyed().insert(cell, site.clone());
        site
    }

    /// The structures whose footprint or rubble reaches into chunk column `(cx, cz)`: the pinned
    /// ones in file order, then the hashed one.
    pub(crate) fn sites_of_chunk(
        &self,
        cx: i32,
        cz: i32,
        ground: impl Fn(f32, f32) -> GroundSample,
    ) -> Vec<Arc<StructureSite>> {
        let (x, z) = (cx * CHUNK_SIZE, cz * CHUNK_SIZE);
        let cell = (x.div_euclid(CELL_VOXELS), z.div_euclid(CELL_VOXELS));
        let last = CHUNK_SIZE - 1;
        (self.pinned_in_cell(cell).cloned())
            .chain(self.site_of_cell(cell, &ground))
            .filter(|s| {
                rect_distance(s.min_xz, s.size_xz, (x, x + last), (z, z + last)) <= RUBBLE_REACH
            })
            .collect()
    }

    /// The sites whose footprint overlaps a rectangle in metres, by cell row, then column; in a
    /// cell the pinned ones come first.
    pub(crate) fn sites_in(
        &self,
        min_m: (f32, f32),
        max_m: (f32, f32),
        ground: impl Fn(f32, f32) -> GroundSample,
    ) -> impl Iterator<Item = Arc<StructureSite>> {
        let voxel = |m: f32| (m / VOXEL_SIZE_M).floor() as i32;
        let (x, z) = (
            (voxel(min_m.0), voxel(max_m.0)),
            (voxel(min_m.1), voxel(max_m.1)),
        );
        let cells = |r: (i32, i32)| r.0.div_euclid(CELL_VOXELS)..=r.1.div_euclid(CELL_VOXELS);
        let columns = cells(x);
        cells(z)
            .flat_map(move |cz| columns.clone().map(move |cx| (cx, cz)))
            .flat_map(move |cell| {
                // A pinned structure may reach several cells: it counts in the first one queried.
                let first = move |s: &&Arc<StructureSite>| {
                    let (xs, zs) = reached_cells(s);
                    let of = |r: i32, q: i32| r.max(q.div_euclid(CELL_VOXELS));
                    cell == (of(*xs.start(), x.0), of(*zs.start(), z.0))
                };
                (self.pinned_in_cell(cell).filter(first).cloned())
                    .chain(self.site_of_cell(cell, &ground))
            })
            .filter(move |s| rect_distance(s.min_xz, s.size_xz, x, z) == 0)
    }

    /// Whether a footprint lies within `radius_m` of a point (measured per axis).
    pub(crate) fn near(
        &self,
        (x_m, z_m): (f32, f32),
        radius_m: f32,
        ground: impl Fn(f32, f32) -> GroundSample,
    ) -> bool {
        self.sites_in(
            (x_m - radius_m, z_m - radius_m),
            (x_m + radius_m, z_m + radius_m),
            ground,
        )
        .next()
        .is_some()
    }

    /// Stamps the parts of `sites` (those of [`Self::sites_of_chunk`]) inside chunk `pos` into
    /// `buf`, laid out `[z][x][y]`. Every column belongs to the nearest of them. `column` gives
    /// the generated ground of the chunk's columns, indexed `z * CHUNK_SIZE + x`.
    pub(crate) fn stamp(
        &self,
        sites: &[Arc<StructureSite>],
        pos: ChunkPos,
        buf: &mut [Voxel],
        column: impl Fn(usize) -> GroundColumn,
    ) {
        let cs = CHUNK_SIZE;
        let origin = pos.0 * cs;
        for (c, out) in buf.chunks_exact_mut(cs as usize).enumerate() {
            let (x, z) = (origin.x + c as i32 % cs, origin.z + c as i32 / cs);
            let Some(site) = sites.iter().min_by_key(|s| s.outside_by(x, z)) else {
                return;
            };
            let ground = column(c);
            if site.outside_by(x, z) > RUBBLE_REACH || ground.wet {
                continue;
            }
            let mut writer = ColumnWriter {
                out,
                base_j: origin.y,
            };
            self.stamp_column(site, (x, z), ground.top_j, &mut writer);
        }
    }

    /// Writes one column of a site whose highest ground row is `top_j`.
    fn stamp_column(
        &self,
        site: &StructureSite,
        (x, z): (i32, i32),
        top_j: i32,
        w: &mut ColumnWriter<'_>,
    ) {
        let (wall, floor_j) = (site.wall, site.floor_j);
        let at = site.to_local(x, z);
        let rubble = self.rubble(site, (x, z), at);
        if !site.contains_xz(x, z) {
            let (from_door, along) = (-at.1, (at.0 - site.local_size().0 / 2).abs());
            if site.entrance_xz.is_some()
                && (1..=APPROACH).contains(&from_door)
                && along <= DOOR_WIDTH / 2
            {
                w.fill(floor_j + 1, top_j + COVER_MAX, Voxel::AIR);
                if site.rule.is_none() {
                    // Steps down from a doorway above the ground.
                    w.fill(top_j + 1, floor_j - from_door, wall);
                }
            }
            if rubble > 0 {
                // The block replaces the plant that stood there.
                w.fill(top_j + 1, top_j + COVER_MAX, Voxel::AIR);
                w.fill(top_j + 1, top_j + rubble, wall);
            }
            return;
        }

        let (eu, ev) = site.edges(at);
        let edge = eu.min(ev);
        let rim = edge < WALL;
        // The room: everything above the floor, ground and plants included.
        let clear_to = (floor_j + site.height_voxels).max(top_j + COVER_MAX);
        w.fill(floor_j + 1, clear_to, Voxel::AIR);
        // The footing, into the ground under the walls and down to it under the floor.
        let footing_from = if rim { top_j + 1 - EMBED } else { top_j + 1 };
        w.fill(footing_from, floor_j, wall);
        if rim {
            w.fill(floor_j + 1 - FLOOR_SLAB, floor_j, wall);
        } else if top_j < floor_j || !self.floor_worn(site, at) {
            w.fill(floor_j + 1 - FLOOR_SLAB, floor_j, site.floor);
        }

        if site.kind == StructureKind::BrokenPillars {
            let rise = self.pillar_rise(site, at).max(if rim { 0 } else { rubble });
            w.fill(floor_j + 1, floor_j + rise, wall);
        } else if rim {
            self.stamp_wall(site, at, (x, z), top_j, wall, w);
        } else {
            let divider = site
                .divider
                .as_ref()
                .is_some_and(|(v, gap)| (*v..v + WALL - 1).contains(&at.1) && !gap.contains(&at.0));
            let rise = if divider {
                (self.wall_rise(site, at) * 2 / 3).max(MIN_STUB)
            } else {
                rubble
            };
            w.fill(floor_j + 1, floor_j + rise, wall);
            if self.roofed(site, at) {
                let roof_j = floor_j + site.height_voxels;
                w.fill(roof_j + 1 - ROOF_SLAB, roof_j, wall);
            }
        }
    }

    /// Writes one column of the outer walls above the floor.
    fn stamp_wall(
        &self,
        site: &StructureSite,
        at: (i32, i32),
        (x, z): (i32, i32),
        top_j: i32,
        wall: Voxel,
        w: &mut ColumnWriter<'_>,
    ) {
        let floor_j = site.floor_j;
        let standing = self.standing_rise(site, at);
        let holes: Vec<&Opening> = site
            .openings
            .iter()
            .filter(|o| site.in_opening(o, at))
            .collect();
        // Where the ground outside is higher than the floor the wall holds it back.
        let retaining = if holes.is_empty() {
            top_j + 1 - floor_j
        } else {
            0
        };
        w.fill(floor_j + 1, floor_j + standing.max(retaining), wall);
        for o in holes {
            w.fill(floor_j + o.rise.start, floor_j + o.rise.end - 1, Voxel::AIR);
        }
        // Weathered face: chips of the outermost layer, only where the layer behind stands at
        // least as high, so what is left of the face keeps its hold.
        let (eu, ev) = site.edges(at);
        if eu.min(ev) != 0 || eu.max(ev) < WALL {
            return;
        }
        let (lu, lv) = site.local_size();
        let behind = match at {
            (0, v) => (1, v),
            (u, 0) => (u, 1),
            (u, v) if u == lu - 1 => (u - 1, v),
            (u, _) => (u, lv - 2),
        };
        if self.standing_rise(site, behind) < standing {
            return;
        }
        for j in w.rows((floor_j + 1).max(top_j + 2), floor_j + standing) {
            let n = self
                .chip_noise
                .get_noise_3d(centre_m(x), centre_m(j), centre_m(z));
            if 0.5 + 0.5 * n > 1.0 - 0.35 * site.decay {
                w.fill(j, j, Voxel::AIR);
            }
        }
    }
}

/// The macro cells the footprint of a structure or its rubble reaches, along x and z.
fn reached_cells(s: &StructureSite) -> (RangeInclusive<i32>, RangeInclusive<i32>) {
    let cells = |min: i32, len: i32| {
        (min - RUBBLE_REACH).div_euclid(CELL_VOXELS)
            ..=(min + len - 1 + RUBBLE_REACH).div_euclid(CELL_VOXELS)
    };
    (
        cells(s.min_xz.0, s.size_xz.0),
        cells(s.min_xz.1, s.size_xz.1),
    )
}

/// Samples the ground under and around a footprint; nothing if water stands there or `accept`
/// refuses a sample.
fn survey(
    min_xz: (i32, i32),
    size_xz: (i32, i32),
    ground: &impl Fn(f32, f32) -> GroundSample,
    accept: impl Fn(&GroundSample) -> bool,
) -> Option<Survey> {
    let points = |min: i32, len: i32| {
        let (lo, span) = (min - SURVEY_BORDER, len - 1 + 2 * SURVEY_BORDER);
        let n = (span + SURVEY_STEP - 1) / SURVEY_STEP;
        (0..=n).map(move |i| centre_m(lo + span * i / n))
    };
    let (mut lo_m, mut hi_m, mut water_m) = (f32::MAX, f32::MIN, f32::MIN);
    for z in points(min_xz.1, size_xz.1) {
        for x in points(min_xz.0, size_xz.0) {
            let g = ground(x, z);
            if !accept(&g) {
                return None;
            }
            lo_m = lo_m.min(g.height_m);
            hi_m = hi_m.max(g.height_m);
            water_m = water_m.max(g.water_level_m.unwrap_or(f32::MIN));
            if water_m > lo_m - WATER_CLEARANCE_M {
                return None;
            }
        }
    }
    Some(Survey { lo_m, hi_m })
}

/// Turns the doorway of a structure to its highest side and returns the ground height before it:
/// a floor level with it mostly stands on its footing instead of in a pit. Pillars have no
/// doorway and stand on the highest ground.
fn turn_to_high_side(
    site: &mut StructureSite,
    survey: &Survey,
    ground: &impl Fn(f32, f32) -> GroundSample,
) -> f32 {
    if site.kind == StructureKind::BrokenPillars {
        return survey.hi_m;
    }
    let front = |facing: u8| {
        let mut s = site.clone();
        s.facing = facing;
        let mid = s.local_size().0 / 2;
        let sum: f32 = [-3, 0, 3]
            .iter()
            .map(|du| {
                let (x, z) = s.to_world(mid + du, -3);
                ground(centre_m(x), centre_m(z)).height_m
            })
            .sum();
        sum / 3.0
    };
    let (facing, height_m) = (0..4u8)
        .map(|f| (f, front(f)))
        .fold((0, f32::MIN), |a, b| if b.1 > a.1 { b } else { a });
    site.facing = facing;
    height_m
}

/// Writes rows of one voxel column, clipped to its chunk.
struct ColumnWriter<'a> {
    out: &'a mut [Voxel],
    /// Global row of the first voxel of `out`.
    base_j: i32,
}

impl ColumnWriter<'_> {
    /// The rows `from ..= to` that are inside the chunk.
    fn rows(&self, from: i32, to: i32) -> Range<i32> {
        let end = (to + 1).min(self.base_j + self.out.len() as i32);
        from.max(self.base_j)..end
    }

    /// Sets the rows `from ..= to` to `v`.
    fn fill(&mut self, from: i32, to: i32, v: Voxel) {
        for j in self.rows(from, to) {
            self.out[(j - self.base_j) as usize] = v;
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn local_coordinates_round_trip_on_every_side() {
        for facing in 0..4u8 {
            let site = StructureSite {
                rule: None,
                kind: StructureKind::Foundation,
                min_xz: (-70, 45),
                size_xz: (40, 55),
                floor_j: 0,
                height_voxels: 10,
                entrance_xz: None,
                decay: 0.0,
                wall: Voxel::AIR,
                floor: Voxel::AIR,
                seed: 1,
                facing,
                openings: Vec::new(),
                divider: None,
            };
            let (lu, lv) = site.local_size();
            for x in -70..-30 {
                for z in 45..100 {
                    let (u, v) = site.to_local(x, z);
                    assert!((0..lu).contains(&u) && (0..lv).contains(&v));
                    assert_eq!(site.to_world(u, v), (x, z));
                    assert!(site.contains_xz(x, z));
                }
            }
            assert_eq!(site.outside_by(-73, 50), 3);
            assert_eq!(site.outside_by(-30, 50), 1);
        }
    }

    #[test]
    fn damage_never_shrinks_with_decay() {
        for i in 0..=20 {
            let n = i as f32 / 20.0;
            assert_eq!(damage(n, 0.0), 0.0);
            for k in 0..20 {
                let d = k as f32 / 20.0;
                assert!(damage(n, d + 0.05) >= damage(n, d));
            }
        }
    }

    #[test]
    fn a_chunk_lies_in_one_macro_cell_and_sites_keep_to_theirs() {
        assert_eq!(CELL_VOXELS % CHUNK_SIZE, 0);
        const { assert!(CELL_MARGIN > RUBBLE_REACH) };
        let registry = MaterialRegistry::load_bundled().expect("materials");
        let mut data = StructureRegistry::load_bundled(&registry).expect("structures");
        for r in &mut data.rules {
            r.density_per_km2 = 80.0;
            r.footprint_m = (3.0, 24.0);
        }
        let s = Structures::new(9, &data, &registry).expect("rules");
        let mut n = 0;
        for cz in -20..20 {
            for cx in -20..20 {
                let Some(c) = s.candidate(cx, cz, 5) else {
                    continue;
                };
                n += 1;
                for (min, len, cell) in
                    [(c.min_xz.0, c.size_xz.0, cx), (c.min_xz.1, c.size_xz.1, cz)]
                {
                    assert!(min >= cell * CELL_VOXELS + CELL_MARGIN);
                    assert!(min + len <= (cell + 1) * CELL_VOXELS - CELL_MARGIN);
                }
            }
        }
        // 240 sites per km^2 on 244 cells per km^2.
        assert!(n > 1500, "{n} candidates");
    }

    #[test]
    fn a_disabled_registry_places_nothing() {
        let registry = MaterialRegistry::load_bundled().expect("materials");
        let mut data = StructureRegistry::load_bundled(&registry).expect("structures");
        data.enabled = false;
        let s = Structures::new(9, &data, &registry).expect("rules");
        assert!((0..500).all(|c| s.candidate(c, 3, 0).is_none()));
        assert_eq!(s.max_rise_m(), 0.0);
    }
}
