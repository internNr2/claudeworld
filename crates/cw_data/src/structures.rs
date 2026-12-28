//! Procedural structure rules (`assets/data/structures.ron`): the weathered ruins that worldgen
//! stamps into the terrain.
//!
//! Rules name materials as strings (data keys); [`StructureRegistry::resolve`] validates them and
//! turns them into [`MaterialId`]s. Rust never matches on a rule or material name.
//!
//! Besides the rules, `pinned` names single ruins at given places, such as real buildings.

use crate::material::Phase;
use crate::registry::MaterialRegistry;
use cw_core::ids::MaterialId;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Edge of the macro grid cell that holds at most one structure, m.
pub const STRUCTURE_CELL_M: f32 = 64.0;
/// Smallest side of a structure, m (two walls and room to walk between them).
pub const MIN_STRUCTURE_FOOTPRINT_M: f32 = 3.0;
/// Largest side of a structure, m (it must fit well inside a [`STRUCTURE_CELL_M`] cell).
pub const MAX_STRUCTURE_FOOTPRINT_M: f32 = 24.0;
/// Lowest height of any structure, m.
pub const MIN_STRUCTURE_HEIGHT_M: f32 = 0.3;
/// Largest height of any structure, m.
pub const MAX_STRUCTURE_HEIGHT_M: f32 = 24.0;
/// Lowest height of a structure people walk into (a doorway and its lintel), m.
pub const MIN_ENTERABLE_HEIGHT_M: f32 = 2.6;
/// Steepest ground a rule may ask for, degrees.
pub const MAX_STRUCTURE_SLOPE_DEG: f32 = 30.0;

/// Largest side of a [`PinnedStructure`], m.
pub const MAX_PINNED_FOOTPRINT_M: f32 = 48.0;
/// Least gap between the footprints of two [`PinnedStructure`]s, m: room for their rubble and the
/// approach to their doorways.
pub const MIN_PINNED_GAP_M: f32 = 2.0;

/// Errors of the structure data.
#[derive(Debug, Error)]
pub enum StructureError {
    /// The file could not be read.
    #[error("cannot read {}: {source}", path.display())]
    Io {
        /// The path that failed.
        path: PathBuf,
        /// Underlying error.
        source: std::io::Error,
    },
    /// The file is not valid RON for the schema.
    #[error("cannot parse {}: {source}", path.display())]
    Parse {
        /// The offending file.
        path: PathBuf,
        /// Underlying RON error with position.
        source: Box<ron::error::SpannedError>,
    },
    /// A rule is invalid.
    #[error("structure rule `{rule}`: {message}")]
    BadRule {
        /// Name of the rule.
        rule: String,
        /// What is wrong.
        message: String,
    },
    /// A pinned structure is invalid.
    #[error("pinned structure {index} at ({x_m}, {z_m}) m: {message}")]
    BadPinned {
        /// Position in the file, from 0.
        index: usize,
        /// Its [`PinnedStructure::x_m`].
        x_m: f32,
        /// Its [`PinnedStructure::z_m`].
        z_m: f32,
        /// What is wrong.
        message: String,
    },
    /// The rules ask for more sites than the macro grid has cells.
    #[error("the structure rules ask for {total} sites per km^2; at most {max} fit")]
    TooDense {
        /// Sum of the densities.
        total: f32,
        /// Cells per km^2.
        max: f32,
    },
}

/// The architecture a rule stamps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum StructureKind {
    /// Low broken walls around a floor slab, with a doorway.
    Foundation,
    /// Hollow walls with a doorway, window embrasures and a partly fallen roof slab.
    BunkerShell,
    /// A tall roofless shell with a doorway and slit windows on every storey.
    Watchtower,
    /// A raised platform with two rows of snapped pillars.
    BrokenPillars,
}

impl StructureKind {
    /// Whether the kind has full-height walls with a doorway people walk through.
    pub fn is_enterable(self) -> bool {
        matches!(self, Self::BunkerShell | Self::Watchtower)
    }
}

/// One rule of `structures.ron`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructureRule {
    /// Unique snake_case name.
    pub name: String,
    /// The architecture.
    pub kind: StructureKind,
    /// Material (data key) of the walls, footing, pillars, roof and rubble. A solid.
    pub wall_material: String,
    /// Material (data key) of the floor slab. A solid or loose ground.
    pub floor_material: String,
    /// Smallest and largest length of a side, m.
    pub footprint_m: (f32, f32),
    /// Smallest and largest height of the walls or pillars above the floor, m.
    pub height_m: (f32, f32),
    /// How much of the upper walls and roof is broken away, `0` (intact) to `1`.
    pub decay: f32,
    /// Expected sites per km^2 before the terrain checks; `0` switches the rule off.
    pub density_per_km2: f32,
    /// Steepest ground a site may stand on, degrees.
    pub max_slope_deg: f32,
}

/// A rule with its materials resolved to ids.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedStructureRule {
    /// The data of the rule.
    pub rule: StructureRule,
    /// [`StructureRule::wall_material`] by id.
    pub wall: MaterialId,
    /// [`StructureRule::floor_material`] by id.
    pub floor: MaterialId,
}

/// A single ruin at a given place. It is built on any dry ground, however steep: its footing
/// follows the slope down.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinnedStructure {
    /// World position of the middle of the footprint, m east of the west edge.
    pub x_m: f32,
    /// World position of the middle of the footprint, m south of the north edge.
    pub z_m: f32,
    /// Length of the footprint along x, m.
    pub width_m: f32,
    /// Length of the footprint along z, m.
    pub depth_m: f32,
    /// Height of the walls or pillars above the floor, m.
    pub height_m: f32,
    /// The architecture.
    pub kind: StructureKind,
    /// Material (data key) as in [`StructureRule::wall_material`].
    pub wall_material: String,
    /// Material (data key) as in [`StructureRule::floor_material`].
    pub floor_material: String,
    /// How much of the upper walls and roof is broken away, `0` (intact) to `1`.
    pub decay: f32,
}

/// A pinned structure with its materials resolved to ids.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedPinned {
    /// The data of the structure.
    pub pinned: PinnedStructure,
    /// [`PinnedStructure::wall_material`] by id.
    pub wall: MaterialId,
    /// [`PinnedStructure::floor_material`] by id.
    pub floor: MaterialId,
}

/// All structure rules in file order (deterministic). The default has none and is disabled.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructureRegistry {
    /// Whether worldgen places structures at all.
    pub enabled: bool,
    /// The rules in file order.
    pub rules: Vec<StructureRule>,
    /// Ruins at given places. Those of the rules keep clear of them.
    #[serde(default)]
    pub pinned: Vec<PinnedStructure>,
}

fn check_range(label: &str, (lo, hi): (f32, f32), (min, max): (f32, f32)) -> Result<(), String> {
    // Comparisons with NaN are false, so a NaN is rejected too.
    if min <= lo && lo <= hi && hi <= max {
        Ok(())
    } else {
        Err(format!(
            "{label} must satisfy {min} <= min <= max <= {max}, got {lo}..{hi}"
        ))
    }
}

fn check_height(kind: StructureKind, height_m: (f32, f32)) -> Result<(), String> {
    let min_height_m = if kind.is_enterable() {
        MIN_ENTERABLE_HEIGHT_M
    } else {
        MIN_STRUCTURE_HEIGHT_M
    };
    check_range("height_m", height_m, (min_height_m, MAX_STRUCTURE_HEIGHT_M))
}

fn check_decay(decay: f32) -> Result<(), String> {
    if (0.0..=1.0).contains(&decay) {
        Ok(())
    } else {
        Err(format!("decay must be within [0, 1], got {decay}"))
    }
}

fn check_pinned(p: &PinnedStructure) -> Result<(), String> {
    for (label, v) in [("x_m", p.x_m), ("z_m", p.z_m)] {
        if !(v >= 0.0 && v.is_finite()) {
            return Err(format!("{label} must be zero or positive, got {v}"));
        }
    }
    for (label, v) in [("width_m", p.width_m), ("depth_m", p.depth_m)] {
        let range = (MIN_STRUCTURE_FOOTPRINT_M, MAX_PINNED_FOOTPRINT_M);
        check_range(label, (v, v), range)?;
    }
    check_height(p.kind, (p.height_m, p.height_m))?;
    check_decay(p.decay)
}

fn check_rule(r: &StructureRule) -> Result<(), String> {
    let snake = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
    if r.name.is_empty() || !r.name.chars().all(snake) {
        return Err("name must be non-empty snake_case".into());
    }
    check_range(
        "footprint_m",
        r.footprint_m,
        (MIN_STRUCTURE_FOOTPRINT_M, MAX_STRUCTURE_FOOTPRINT_M),
    )?;
    check_height(r.kind, r.height_m)?;
    check_decay(r.decay)?;
    if !(r.density_per_km2.is_finite() && r.density_per_km2 >= 0.0) {
        return Err(format!(
            "density_per_km2 must be zero or positive, got {}",
            r.density_per_km2
        ));
    }
    if !(0.0..=MAX_STRUCTURE_SLOPE_DEG).contains(&r.max_slope_deg) {
        return Err(format!(
            "max_slope_deg must be within [0, {MAX_STRUCTURE_SLOPE_DEG}], got {}",
            r.max_slope_deg
        ));
    }
    Ok(())
}

fn material_id(
    materials: &MaterialRegistry,
    label: &str,
    name: &str,
    phases: &[Phase],
) -> Result<MaterialId, String> {
    let id = materials
        .id_of(name)
        .ok_or_else(|| format!("unknown {label} `{name}`"))?;
    match materials.get(id) {
        Some(m) if phases.contains(&m.phase) => Ok(id),
        _ => Err(format!("{label} `{name}` must be one of {phases:?}")),
    }
}

/// Wall and floor by id.
fn wall_and_floor(
    materials: &MaterialRegistry,
    wall: &str,
    floor: &str,
) -> Result<(MaterialId, MaterialId), String> {
    let ground = [Phase::Solid, Phase::Granular];
    Ok((
        material_id(materials, "wall_material", wall, &[Phase::Solid])?,
        material_id(materials, "floor_material", floor, &ground)?,
    ))
}

impl StructureRegistry {
    /// Parses RON text (`path` is only used in error messages). Call [`Self::resolve`] to
    /// validate the rules.
    pub fn parse(text: &str, path: &Path) -> Result<Self, StructureError> {
        ron::from_str(text).map_err(|source| StructureError::Parse {
            path: path.to_path_buf(),
            source: Box::new(source),
        })
    }

    /// Loads a structure file and validates it against `materials`.
    pub fn load_file(path: &Path, materials: &MaterialRegistry) -> Result<Self, StructureError> {
        let text = std::fs::read_to_string(path).map_err(|source| StructureError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let registry = Self::parse(&text, path)?;
        registry.validate(materials)?;
        Ok(registry)
    }

    /// Loads and validates `structures.ron` from the active [data pack](crate::pack), else from
    /// `assets/data`.
    pub fn load_bundled(materials: &MaterialRegistry) -> Result<Self, StructureError> {
        Self::load_file(&crate::data_path("structures.ron"), materials)
    }

    /// Checks every rule and pinned structure (names, ranges, densities, gaps, known materials of
    /// a fitting phase).
    pub fn validate(&self, materials: &MaterialRegistry) -> Result<(), StructureError> {
        self.resolve(materials)?;
        self.resolve_pinned(materials).map(|_| ())
    }

    /// Validates every rule and resolves its materials to ids, in file order. A disabled
    /// registry is validated just the same.
    pub fn resolve(
        &self,
        materials: &MaterialRegistry,
    ) -> Result<Vec<ResolvedStructureRule>, StructureError> {
        let mut seen = std::collections::BTreeSet::new();
        let mut out = Vec::with_capacity(self.rules.len());
        for r in &self.rules {
            let bad = |message: String| StructureError::BadRule {
                rule: r.name.clone(),
                message,
            };
            check_rule(r).map_err(bad)?;
            if !seen.insert(r.name.as_str()) {
                return Err(bad("duplicate rule name".into()));
            }
            let (wall, floor) =
                wall_and_floor(materials, &r.wall_material, &r.floor_material).map_err(bad)?;
            out.push(ResolvedStructureRule {
                rule: r.clone(),
                wall,
                floor,
            });
        }
        let total: f32 = self.rules.iter().map(|r| r.density_per_km2).sum();
        let max = 1.0e6 / (STRUCTURE_CELL_M * STRUCTURE_CELL_M);
        if total > max {
            return Err(StructureError::TooDense { total, max });
        }
        Ok(out)
    }

    /// Validates every pinned structure and resolves its materials to ids, in file order. A
    /// disabled registry is validated just the same.
    pub fn resolve_pinned(
        &self,
        materials: &MaterialRegistry,
    ) -> Result<Vec<ResolvedPinned>, StructureError> {
        let bad = |index: usize, message: String| StructureError::BadPinned {
            index,
            x_m: self.pinned[index].x_m,
            z_m: self.pinned[index].z_m,
            message,
        };
        let mut out = Vec::with_capacity(self.pinned.len());
        for (i, p) in self.pinned.iter().enumerate() {
            check_pinned(p).map_err(|m| bad(i, m))?;
            let (wall, floor) = wall_and_floor(materials, &p.wall_material, &p.floor_material)
                .map_err(|m| bad(i, m))?;
            out.push(ResolvedPinned {
                pinned: p.clone(),
                wall,
                floor,
            });
        }
        // A sweep from west to east: only structures that start before this one ends can touch it.
        let west = |i: usize| self.pinned[i].x_m - 0.5 * self.pinned[i].width_m;
        let mut order: Vec<usize> = (0..self.pinned.len()).collect();
        order.sort_by(|&a, &b| west(a).total_cmp(&west(b)).then(a.cmp(&b)));
        for (k, &i) in order.iter().enumerate() {
            let a = &self.pinned[i];
            let reach = a.x_m + 0.5 * a.width_m + MIN_PINNED_GAP_M;
            let touches = |&&j: &&usize| {
                let b = &self.pinned[j];
                (a.z_m - b.z_m).abs() < 0.5 * (a.depth_m + b.depth_m) + MIN_PINNED_GAP_M
            };
            let near = order[k + 1..].iter().take_while(|&&j| west(j) < reach);
            if let Some(&j) = near.filter(touches).min() {
                let (first, second) = (i.min(j), i.max(j));
                return Err(bad(
                    second,
                    format!("less than {MIN_PINNED_GAP_M} m from pinned structure {first}"),
                ));
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn materials() -> MaterialRegistry {
        MaterialRegistry::load_bundled().expect("materials")
    }

    fn rule() -> StructureRule {
        StructureRule {
            name: "test_ruin".into(),
            kind: StructureKind::BunkerShell,
            wall_material: "granite".into(),
            floor_material: "gravel".into(),
            footprint_m: (4.0, 9.0),
            height_m: (2.7, 3.0),
            decay: 0.5,
            density_per_km2: 3.0,
            max_slope_deg: 10.0,
        }
    }

    fn resolve(rules: Vec<StructureRule>) -> Result<Vec<ResolvedStructureRule>, StructureError> {
        StructureRegistry {
            enabled: true,
            rules,
            pinned: Vec::new(),
        }
        .resolve(&materials())
    }

    #[test]
    fn bundled_structures_load_and_resolve() {
        let m = materials();
        let reg = StructureRegistry::load_bundled(&m).expect("structures");
        assert!(reg.enabled);
        assert!(reg.rules.len() >= 3);
        for r in reg.resolve(&m).expect("resolve") {
            assert_eq!(m.id_of(&r.rule.wall_material), Some(r.wall));
            assert_eq!(m.id_of(&r.rule.floor_material), Some(r.floor));
        }
    }

    #[test]
    fn a_minimal_file_can_switch_structures_off() {
        let reg = StructureRegistry::parse("(enabled: false, rules: [])", Path::new("t.ron"))
            .expect("parse");
        assert_eq!(reg, StructureRegistry::default());
        assert!(reg.resolve(&materials()).expect("resolve").is_empty());
    }

    #[test]
    fn unknown_fields_are_parse_errors_naming_the_file() {
        let err =
            StructureRegistry::parse("(enabled: true, rules: [], colour: 3)", Path::new("t.ron"))
                .expect_err("unknown field");
        assert!(err.to_string().contains("t.ron"), "{err}");
    }

    #[test]
    fn a_missing_file_is_an_io_error() {
        let err = StructureRegistry::load_file(Path::new("/no/structures.ron"), &materials())
            .expect_err("missing");
        assert!(matches!(err, StructureError::Io { .. }));
    }

    #[test]
    fn invalid_rules_are_rejected() {
        type Edit = fn(&mut StructureRule);
        let cases: [(&str, Edit); 16] = [
            ("snake_case", |r| r.name = "Bad Name".into()),
            ("unknown wall_material", |r| r.wall_material = "nope".into()),
            ("unknown floor_material", |r| {
                r.floor_material = "nope".into()
            }),
            ("wall_material `gravel`", |r| {
                r.wall_material = "gravel".into()
            }),
            ("floor_material `water`", |r| {
                r.floor_material = "water".into()
            }),
            ("footprint_m", |r| r.footprint_m = (9.0, 4.0)),
            ("footprint_m", |r| r.footprint_m = (1.0, 4.0)),
            ("footprint_m", |r| r.footprint_m = (4.0, 40.0)),
            ("height_m", |r| r.height_m = (1.0, 3.0)),
            ("height_m", |r| r.height_m = (f32::NAN, 3.0)),
            ("height_m", |r| r.height_m = (3.0, 100.0)),
            ("decay", |r| r.decay = 1.5),
            ("decay", |r| r.decay = f32::NAN),
            ("density_per_km2", |r| r.density_per_km2 = -1.0),
            ("density_per_km2", |r| r.density_per_km2 = f32::INFINITY),
            ("max_slope_deg", |r| r.max_slope_deg = 60.0),
        ];
        assert!(resolve(vec![rule()]).is_ok());
        for (expect, edit) in cases {
            let mut r = rule();
            edit(&mut r);
            let err = resolve(vec![r]).expect_err(expect).to_string();
            assert!(err.contains(expect), "`{err}` should mention `{expect}`");
        }
    }

    fn pinned(x_m: f32, z_m: f32) -> PinnedStructure {
        PinnedStructure {
            x_m,
            z_m,
            width_m: 12.0,
            depth_m: 8.0,
            height_m: 6.0,
            kind: StructureKind::BunkerShell,
            wall_material: "limestone".into(),
            floor_material: "gravel".into(),
            decay: 0.4,
        }
    }

    fn resolve_pinned(pinned: Vec<PinnedStructure>) -> Result<Vec<ResolvedPinned>, StructureError> {
        StructureRegistry {
            pinned,
            ..StructureRegistry::default()
        }
        .resolve_pinned(&materials())
    }

    #[test]
    fn pinned_structures_parse_and_resolve() {
        let text = r#"(enabled: true, rules: [], pinned: [(x_m: 10.0, z_m: 20.5, width_m: 30.0,
            depth_m: 5.0, height_m: 9.0, kind: Watchtower, wall_material: "limestone",
            floor_material: "gravel", decay: 0.5)])"#;
        let reg = StructureRegistry::parse(text, Path::new("t.ron")).expect("parse");
        let m = materials();
        let all = reg.resolve_pinned(&m).expect("resolve");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].pinned, reg.pinned[0]);
        assert_eq!(Some(all[0].wall), m.id_of("limestone"));
        assert_eq!(Some(all[0].floor), m.id_of("gravel"));
    }

    #[test]
    fn invalid_pinned_structures_are_rejected() {
        type Edit = fn(&mut PinnedStructure);
        let cases: [(&str, Edit); 9] = [
            ("x_m", |p| p.x_m = -1.0),
            ("z_m", |p| p.z_m = f32::NAN),
            ("width_m", |p| p.width_m = 90.0),
            ("depth_m", |p| p.depth_m = 1.0),
            ("height_m", |p| p.height_m = 2.0),
            ("decay", |p| p.decay = 1.1),
            ("unknown wall_material", |p| p.wall_material = "nope".into()),
            ("wall_material `gravel`", |p| {
                p.wall_material = "gravel".into()
            }),
            ("floor_material `water`", |p| {
                p.floor_material = "water".into()
            }),
        ];
        for (expect, edit) in cases {
            let mut p = pinned(50.0, 50.0);
            edit(&mut p);
            let reg = StructureRegistry {
                pinned: vec![pinned(10.0, 10.0), p],
                ..StructureRegistry::default()
            };
            let err = reg.validate(&materials()).expect_err(expect).to_string();
            assert!(err.contains(expect), "`{err}` should mention `{expect}`");
            assert!(err.contains("pinned structure 1"), "{err}");
        }
    }

    #[test]
    fn pinned_structures_keep_their_distance() {
        // 12 m wide, 8 m deep: 14 and 10 m between the centres leave the gap of 2 m.
        let near = |dx: f32, dz: f32| {
            resolve_pinned(vec![
                pinned(100.0, 100.0),
                pinned(300.0, 100.0),
                pinned(100.0 + dx, 100.0 + dz),
            ])
        };
        for (dx, dz) in [(14.1, 0.0), (-14.1, 0.0), (0.0, 10.1), (13.0, -10.1)] {
            assert!(near(dx, dz).is_ok(), "{dx} {dz}");
        }
        for (dx, dz) in [(13.9, 0.0), (-13.9, 5.0), (0.0, 9.9), (0.0, 0.0)] {
            let err = near(dx, dz).expect_err("too close").to_string();
            assert!(err.contains("from pinned structure 0"), "{err}");
        }
    }

    #[test]
    fn low_structures_need_no_headroom() {
        let mut r = rule();
        r.kind = StructureKind::Foundation;
        r.height_m = (0.4, 1.0);
        assert!(resolve(vec![r]).is_ok());
    }

    #[test]
    fn duplicate_names_and_impossible_densities_are_rejected() {
        let err = resolve(vec![rule(), rule()]).expect_err("duplicate");
        assert!(err.to_string().contains("duplicate"));
        let (mut a, mut b) = (rule(), rule());
        a.density_per_km2 = 200.0;
        b.density_per_km2 = 200.0;
        b.name = "other".into();
        assert!(matches!(
            resolve(vec![a, b]),
            Err(StructureError::TooDense { .. })
        ));
    }
}
