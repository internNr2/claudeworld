//! Real roads (`roads.ron`): the polylines of OpenStreetMap ways that the world generator stamps
//! into the terrain as weathered roadbeds.
//!
//! Roads name their materials as strings (data keys); [`RoadRegistry::resolve`] validates them
//! against the [`MaterialRegistry`] and turns them into [`MaterialId`]s. Rust never matches on a
//! road or material name.
//!
//! The file is optional: [`RoadRegistry::load_optional_bundled`] gives an empty registry when
//! neither the data pack nor `assets/data` has one, so procedural worlds keep exactly the terrain
//! they had before roads existed.

use crate::material::Phase;
use crate::registry::MaterialRegistry;
use cw_core::ids::MaterialId;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// File name of the road data, relative to `assets/data` (a data pack may add it).
pub const ROADS_FILE: &str = "roads.ron";

/// Edge of the spatial grid cell that indexes the road segments, m.
///
/// Worldgen looks a chunk (3.2 m across) up in this grid, so a few cells hold every segment that
/// can reach it and the per-column tests stay O(1). Keep in sync with the stamper.
pub const ROAD_GRID_M: f32 = 64.0;

/// Narrowest road, m (a worn footpath).
pub const MIN_ROAD_WIDTH_M: f32 = 0.6;
/// Widest road, m (a broad avenue).
pub const MAX_ROAD_WIDTH_M: f32 = 24.0;
/// Shortest road that is worth stamping, m (one segment).
pub const MIN_ROAD_LENGTH_M: f32 = 1.0;

/// Errors of the road data.
#[derive(Debug, Error)]
pub enum RoadError {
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
    /// A road is invalid.
    #[error("road {index} ({kind:?}): {message}")]
    BadRoad {
        /// Position in the file, from 0.
        index: usize,
        /// Its [`RoadDef::kind`].
        kind: RoadKind,
        /// What is wrong.
        message: String,
    },
}

/// What a road is used for: the class of the way, which decides how its bed is worn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum RoadKind {
    /// A paved road (street, secondary or service road): a solid, hard-wearing bed.
    Paved,
    /// A track for carts and farm vehicles: a softer, partly overgrown bed.
    Track,
    /// A footpath: a narrow, much overgrown bed.
    Footpath,
}

impl RoadKind {
    /// Whether the bed of this class is laid hard (paved classes keep their edges longest).
    pub fn is_hard(self) -> bool {
        matches!(self, Self::Paved)
    }
}

/// One road of `roads.ron`: a polyline in world metres with the two materials it is made of.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoadDef {
    /// What the road is used for.
    pub kind: RoadKind,
    /// Width of the roadbed, m (the corridor reaches `width_m / 2` either side of the polyline).
    pub width_m: f32,
    /// Material (data key) of the roadbed: a solid or loose ground.
    pub material: String,
    /// Material (data key) the worn outer edge of the roadbed gives way to: a solid or loose
    /// ground.
    pub shoulder_material: String,
    /// The centreline, in world metres `(x, z)` from the north-west corner of the world, in file
    /// order.
    pub points_m: Vec<(f32, f32)>,
}

impl RoadDef {
    /// Length of the centreline, m.
    pub fn length_m(&self) -> f32 {
        self.points_m
            .windows(2)
            .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
            .sum()
    }

    /// Half the width of the roadbed, m.
    pub fn half_width_m(&self) -> f32 {
        0.5 * self.width_m
    }
}

/// A road with its materials resolved to ids.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedRoad {
    /// The data of the road.
    pub road: RoadDef,
    /// [`RoadDef::material`] by id: the roadbed.
    pub material: MaterialId,
    /// [`RoadDef::shoulder_material`] by id: the worn edge.
    pub shoulder: MaterialId,
}

/// Every road of the world in file order (deterministic). The default has none.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoadRegistry {
    /// The roads in file order.
    pub roads: Vec<RoadDef>,
}

/// Named material of `phases`, else the message of a data error.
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

/// Checks the numbers and the shape of a road; the materials are checked by the caller.
fn check_road(r: &RoadDef) -> Result<(), String> {
    if !(MIN_ROAD_WIDTH_M..=MAX_ROAD_WIDTH_M).contains(&r.width_m) {
        return Err(format!(
            "width_m must be within [{MIN_ROAD_WIDTH_M}, {MAX_ROAD_WIDTH_M}], got {}",
            r.width_m
        ));
    }
    if r.points_m.len() < 2 {
        return Err(format!(
            "points_m needs at least two points, got {}",
            r.points_m.len()
        ));
    }
    for (i, (x, z)) in r.points_m.iter().enumerate() {
        if !(x.is_finite() && z.is_finite()) {
            return Err(format!("point {i} is not a finite position"));
        }
    }
    let length_m = r.length_m();
    if !(length_m.is_finite() && length_m >= MIN_ROAD_LENGTH_M) {
        return Err(format!(
            "the centreline is {length_m} m long, at least {MIN_ROAD_LENGTH_M} m is needed"
        ));
    }
    Ok(())
}

impl RoadRegistry {
    /// Parses RON text (`path` is only used in error messages). Call [`Self::resolve`] to
    /// validate the roads.
    pub fn parse(text: &str, path: &Path) -> Result<Self, RoadError> {
        ron::from_str(text).map_err(|source| RoadError::Parse {
            path: path.to_path_buf(),
            source: Box::new(source),
        })
    }

    /// Loads a road file and validates it against `materials`.
    pub fn load_file(path: &Path, materials: &MaterialRegistry) -> Result<Self, RoadError> {
        let text = std::fs::read_to_string(path).map_err(|source| RoadError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let registry = Self::parse(&text, path)?;
        registry.validate(materials)?;
        Ok(registry)
    }

    /// Loads `roads.ron` from the active [data pack](crate::pack), or an empty registry when the
    /// data has no roads: the procedural worlds stay exactly as they were.
    pub fn load_optional_bundled(materials: &MaterialRegistry) -> Result<Self, RoadError> {
        let path = crate::data_path(ROADS_FILE);
        if !path.is_file() {
            return Ok(Self::default());
        }
        Self::load_file(&path, materials)
    }

    /// Whether there are no roads at all.
    pub fn is_empty(&self) -> bool {
        self.roads.is_empty()
    }

    /// Total length of every road, m.
    pub fn total_length_m(&self) -> f32 {
        self.roads.iter().map(RoadDef::length_m).sum()
    }

    /// Checks every road and resolves its materials to ids, in file order.
    pub fn resolve(&self, materials: &MaterialRegistry) -> Result<Vec<ResolvedRoad>, RoadError> {
        let ground = [Phase::Solid, Phase::Granular];
        self.roads
            .iter()
            .enumerate()
            .map(|(index, r)| {
                let bad = |message: String| RoadError::BadRoad {
                    index,
                    kind: r.kind,
                    message,
                };
                check_road(r).map_err(bad)?;
                let material =
                    material_id(materials, "material", &r.material, &ground).map_err(bad)?;
                let shoulder = material_id(
                    materials,
                    "shoulder_material",
                    &r.shoulder_material,
                    &ground,
                )
                .map_err(bad)?;
                Ok(ResolvedRoad {
                    road: r.clone(),
                    material,
                    shoulder,
                })
            })
            .collect()
    }

    /// Checks every road and its materials.
    pub fn validate(&self, materials: &MaterialRegistry) -> Result<(), RoadError> {
        self.resolve(materials).map(|_| ())
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn materials() -> MaterialRegistry {
        MaterialRegistry::load_bundled().expect("materials")
    }

    fn road() -> RoadDef {
        RoadDef {
            kind: RoadKind::Paved,
            width_m: 4.5,
            material: "gravel".into(),
            shoulder_material: "gravel".into(),
            points_m: vec![(10.0, 20.0), (40.0, 20.0), (40.0, 60.0)],
        }
    }

    fn resolve(roads: Vec<RoadDef>) -> Result<Vec<ResolvedRoad>, RoadError> {
        RoadRegistry { roads }.resolve(&materials())
    }

    #[test]
    fn a_minimal_file_can_have_no_roads() {
        let reg = RoadRegistry::parse("(roads: [])", Path::new("t.ron")).expect("parse");
        assert_eq!(reg, RoadRegistry::default());
        assert!(reg.is_empty());
        assert!(reg.resolve(&materials()).expect("resolve").is_empty());
    }

    #[test]
    fn unknown_fields_are_parse_errors_naming_the_file() {
        let err = RoadRegistry::parse("(roads: [], colour: 3)", Path::new("t.ron"))
            .expect_err("unknown field");
        assert!(err.to_string().contains("t.ron"), "{err}");
    }

    #[test]
    fn a_missing_file_is_an_io_error() {
        let err =
            RoadRegistry::load_file(Path::new("/no/roads.ron"), &materials()).expect_err("missing");
        assert!(matches!(err, RoadError::Io { .. }), "{err}");
    }

    #[test]
    fn roads_parse_and_resolve_their_materials() {
        let text = r#"(roads: [(kind: Track, width_m: 2.8, material: "gravel",
            shoulder_material: "topsoil", points_m: [(1.0, 2.0), (5.0, 2.0)]),
            (kind: Footpath, width_m: 1.5, material: "sand", shoulder_material: "loam",
            points_m: [(0.0, 0.0), (0.0, 9.0), (3.0, 12.0)])])"#;
        let reg = RoadRegistry::parse(text, Path::new("t.ron")).expect("parse");
        let m = materials();
        let all = reg.resolve(&m).expect("resolve");
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].road, reg.roads[0]);
        assert_eq!(Some(all[0].material), m.id_of("gravel"));
        assert_eq!(Some(all[0].shoulder), m.id_of("topsoil"));
        assert_eq!(Some(all[1].material), m.id_of("sand"));
        assert_eq!(all[1].road.kind, RoadKind::Footpath);
        assert!((reg.total_length_m() - (4.0 + 9.0 + 18.0f32.sqrt())).abs() < 1e-3);
        assert!(RoadKind::Paved.is_hard() && !RoadKind::Track.is_hard());
    }

    #[test]
    fn invalid_roads_are_rejected() {
        type Edit = fn(&mut RoadDef);
        let cases: [(&str, Edit); 9] = [
            ("unknown material", |r| r.material = "nope".into()),
            ("unknown shoulder_material", |r| {
                r.shoulder_material = "nope".into()
            }),
            ("material `water`", |r| r.material = "water".into()),
            ("shoulder_material `air`", |r| {
                r.shoulder_material = "air".into()
            }),
            ("width_m", |r| r.width_m = 0.1),
            ("width_m", |r| r.width_m = 99.0),
            ("width_m", |r| r.width_m = f32::NAN),
            ("at least two points", |r| r.points_m.truncate(1)),
            ("is not a finite position", |r| {
                r.points_m[1].0 = f32::INFINITY
            }),
        ];
        assert!(resolve(vec![road()]).is_ok());
        for (expect, edit) in cases {
            let mut r = road();
            edit(&mut r);
            let err = resolve(vec![r]).expect_err(expect).to_string();
            assert!(err.contains(expect), "`{err}` should mention `{expect}`");
            assert!(err.contains("road 0"), "{err}");
        }
    }

    #[test]
    fn a_degenerate_centreline_is_rejected() {
        let mut r = road();
        r.points_m = vec![(5.0, 5.0), (5.0, 5.0)];
        let err = resolve(vec![r]).expect_err("no length").to_string();
        assert!(err.contains("at least"), "{err}");
    }

    #[test]
    fn missing_roads_are_not_an_error() {
        // The bundled data has no roads: procedural worlds keep their terrain.
        let reg = RoadRegistry::load_optional_bundled(&materials()).expect("optional");
        assert!(reg.is_empty());
        assert!(reg.roads.is_empty());
    }

    #[test]
    fn the_tuscany_pack_has_real_roads() {
        let root = crate::assets_dir().join("../packs/tuscany_2100");
        let pack = crate::DataPack::open(Some(&root)).expect("pack");
        let path = pack.resolve(ROADS_FILE);
        assert_eq!(path, root.join(ROADS_FILE));
        let m = materials();
        let reg = RoadRegistry::load_file(&path, &m).expect("roads");
        assert!(reg.roads.len() >= 50, "{} roads", reg.roads.len());
        assert!(
            reg.total_length_m() > 10_000.0,
            "{} m",
            reg.total_length_m()
        );
        let kinds: std::collections::BTreeSet<&str> = (reg.roads.iter())
            .map(|r| match r.kind {
                RoadKind::Paved => "paved",
                RoadKind::Track => "track",
                RoadKind::Footpath => "footpath",
            })
            .collect();
        assert_eq!(kinds.len(), 3, "{kinds:?}");
        let size_m = 4000.0;
        for r in &reg.roads {
            assert!(r.width_m > MIN_ROAD_WIDTH_M && r.width_m <= MAX_ROAD_WIDTH_M);
            // Every point lies inside the world or just off it (ways cross the border).
            for (x, z) in &r.points_m {
                assert!((-1.0..=size_m + 1.0).contains(x), "x {x}");
                assert!((-1.0..=size_m + 1.0).contains(z), "z {z}");
            }
        }
    }
}
