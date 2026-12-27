//! Procedural structure rules (`assets/data/structures.ron`): the weathered ruins that worldgen
//! stamps into the terrain.
//!
//! Rules name materials as strings (data keys); [`StructureRegistry::resolve`] validates them and
//! turns them into [`MaterialId`]s. Rust never matches on a rule or material name.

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

/// All structure rules in file order (deterministic). The default has none and is disabled.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructureRegistry {
    /// Whether worldgen places structures at all.
    pub enabled: bool,
    /// The rules in file order.
    pub rules: Vec<StructureRule>,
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
    let min_height_m = if r.kind.is_enterable() {
        MIN_ENTERABLE_HEIGHT_M
    } else {
        MIN_STRUCTURE_HEIGHT_M
    };
    check_range(
        "height_m",
        r.height_m,
        (min_height_m, MAX_STRUCTURE_HEIGHT_M),
    )?;
    if !(0.0..=1.0).contains(&r.decay) {
        return Err(format!("decay must be within [0, 1], got {}", r.decay));
    }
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

    /// Checks every rule (names, ranges, densities, known materials of a fitting phase).
    pub fn validate(&self, materials: &MaterialRegistry) -> Result<(), StructureError> {
        self.resolve(materials).map(|_| ())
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
            out.push(ResolvedStructureRule {
                rule: r.clone(),
                wall: material_id(
                    materials,
                    "wall_material",
                    &r.wall_material,
                    &[Phase::Solid],
                )
                .map_err(bad)?,
                floor: material_id(
                    materials,
                    "floor_material",
                    &r.floor_material,
                    &[Phase::Solid, Phase::Granular],
                )
                .map_err(bad)?,
            });
        }
        let total: f32 = self.rules.iter().map(|r| r.density_per_km2).sum();
        let max = 1.0e6 / (STRUCTURE_CELL_M * STRUCTURE_CELL_M);
        if total > max {
            return Err(StructureError::TooDense { total, max });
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
