//! Projectiles (`assets/data/projectiles.ron`, R12 stage 1): everything that is shot or slung,
//! from a pebble to an energy bolt. The code reads the properties and never names a projectile.

use crate::error::DataError;
use crate::material::Phase;
use crate::registry::MaterialRegistry;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Hardness (Mohs) that no projectile breaks: a material this hard is unbreakable.
pub const UNBREAKABLE_MOHS: f32 = 10.0;
/// Fastest projectile, m/s.
pub const MAX_MUZZLE_SPEED_M_S: f32 = 1500.0;
/// Largest crater, m.
pub const MAX_CRATER_RADIUS_M: f32 = 2.0;

/// How a projectile harms what it hits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProjectileKind {
    /// By its impact: harms everything.
    Kinetic,
    /// By an electromagnetic pulse: harms machines and electronics, not living things.
    Emp,
}

/// A projectile preset.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectileDef {
    /// Stable snake_case key.
    pub name: String,
    /// Name shown to the player.
    pub display_name: String,
    /// How it harms.
    pub kind: ProjectileKind,
    /// Mass in kg.
    pub mass_kg: f32,
    /// Speed at launch in m/s.
    pub muzzle_speed_m_s: f32,
    /// `k` of the quadratic drag `dv/dt = -k |v| v`, in 1/m.
    pub drag_coeff: f32,
    /// Share of the gravity that pulls on it.
    pub gravity_scale: f32,
    /// Hit points taken from what it hits.
    pub damage: f32,
    /// Hardest material (Mohs) a hit breaks out; below [`UNBREAKABLE_MOHS`].
    pub penetration_mohs: f32,
    /// Reach of the crater around the hit, m.
    pub crater_radius_m: f32,
    /// Colour of the tracer, the sparks and the flash.
    pub tracer_color_srgb: (u8, u8, u8),
    /// Brightness of the tracer.
    pub emissive_intensity: f32,
    /// Tag of the material a shot uses up, [`ProjectileDef::mass_kg`] of it (`None`: free).
    pub ammo_tag: Option<String>,
    /// Time between two shots of one shooter, s.
    pub cooldown_s: f32,
}

/// Contents of `projectiles.ron`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectilesFile {
    projectiles: Vec<ProjectileDef>,
}

/// Errors loading the projectiles.
#[derive(Debug, Error)]
pub enum ProjectilesError {
    /// Reading or parsing the file failed.
    #[error(transparent)]
    Data(#[from] DataError),
    /// A value is out of its range.
    #[error("{} (projectiles): {message}", file.display())]
    Invalid {
        /// The file.
        file: PathBuf,
        /// What is wrong.
        message: String,
    },
}

impl ProjectileDef {
    /// Checks every value, and that a material carries the ammunition tag.
    fn validate(&self, materials: &MaterialRegistry) -> Result<(), String> {
        let n = &self.name;
        if n.is_empty() || !n.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
            return Err(format!("name `{n}` is not snake_case"));
        }
        if self.display_name.trim().is_empty() {
            return Err(format!("{n}.display_name is empty"));
        }
        for (field, v) in [
            ("mass_kg", self.mass_kg),
            ("muzzle_speed_m_s", self.muzzle_speed_m_s),
        ] {
            if !(v.is_finite() && v > 0.0) {
                return Err(format!("{n}.{field} must be positive and finite, got {v}"));
            }
        }
        for (field, v, max) in [
            (
                "muzzle_speed_m_s",
                self.muzzle_speed_m_s,
                MAX_MUZZLE_SPEED_M_S,
            ),
            ("drag_coeff", self.drag_coeff, f32::MAX),
            ("gravity_scale", self.gravity_scale, f32::MAX),
            ("damage", self.damage, f32::MAX),
            ("crater_radius_m", self.crater_radius_m, MAX_CRATER_RADIUS_M),
            ("emissive_intensity", self.emissive_intensity, f32::MAX),
            ("cooldown_s", self.cooldown_s, f32::MAX),
        ] {
            if !(0.0..=max).contains(&v) {
                return Err(format!("{n}.{field} must be within 0..={max}, got {v}"));
            }
        }
        let p = self.penetration_mohs;
        if !(0.0..UNBREAKABLE_MOHS).contains(&p) {
            return Err(format!(
                "{n}.penetration_mohs must be within 0..{UNBREAKABLE_MOHS}, got {p}"
            ));
        }
        if let Some(tag) = &self.ammo_tag {
            let fits = |m: &crate::Material| {
                matches!(m.phase, Phase::Solid | Phase::Granular) && m.tags.contains(tag)
            };
            if !materials.iter().any(|(_, m)| fits(m)) {
                return Err(format!("{n}.ammo_tag `{tag}` is on no solid material"));
            }
        }
        Ok(())
    }
}

/// The projectiles, in the order of the file.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectileRegistry {
    defs: Vec<ProjectileDef>,
}

impl ProjectileRegistry {
    /// Parses and validates RON text (`origin` only names the file in errors).
    pub fn parse(
        text: &str,
        origin: &Path,
        materials: &MaterialRegistry,
    ) -> Result<Self, ProjectilesError> {
        let file: ProjectilesFile = ron::from_str(text).map_err(|source| DataError::Parse {
            path: origin.to_path_buf(),
            source: Box::new(source),
        })?;
        let invalid = |message| ProjectilesError::Invalid {
            file: origin.to_path_buf(),
            message,
        };
        let defs = file.projectiles;
        if defs.is_empty() {
            return Err(invalid("no projectile is defined".to_owned()));
        }
        for (i, def) in defs.iter().enumerate() {
            def.validate(materials).map_err(invalid)?;
            if defs[..i].iter().any(|d| d.name == def.name) {
                return Err(invalid(format!("`{}` is defined twice", def.name)));
            }
        }
        Ok(Self { defs })
    }

    /// Loads and validates a projectiles file.
    pub fn load_file(path: &Path, materials: &MaterialRegistry) -> Result<Self, ProjectilesError> {
        let text = std::fs::read_to_string(path).map_err(|source| DataError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::parse(&text, path, materials)
    }

    /// Loads `assets/data/projectiles.ron`.
    pub fn load_bundled(materials: &MaterialRegistry) -> Result<Self, ProjectilesError> {
        let path = crate::assets_dir().join("data").join("projectiles.ron");
        Self::load_file(&path, materials)
    }

    /// The projectile at `index`.
    pub fn get(&self, index: usize) -> Option<&ProjectileDef> {
        self.defs.get(index)
    }

    /// The index of the projectile called `name`.
    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.defs.iter().position(|d| d.name == name)
    }

    /// The projectiles in the order of the file.
    pub fn iter(&self) -> impl Iterator<Item = &ProjectileDef> {
        self.defs.iter()
    }

    /// Number of projectiles (at least one).
    pub fn len(&self) -> usize {
        self.defs.len()
    }

    /// Whether there is none (never for a loaded registry).
    pub fn is_empty(&self) -> bool {
        self.defs.is_empty()
    }
}
