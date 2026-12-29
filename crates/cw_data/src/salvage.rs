//! Salvage caches of the ruins (`assets/data/salvage_caches.ron`, R20): a crate is a display name,
//! the material it is drawn of and what it holds. The app places one per ruin and hands the loot to
//! the player; nothing here names a material, all of them come from the registry.

use crate::error::DataError;
use crate::machine::is_snake_case;
use crate::material::Phase;
use crate::registry::MaterialRegistry;
use cw_core::ids::MaterialId;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Most masses one drop may hold, kg (a crate a person carries away, not a lorry).
pub const MAX_CACHE_DROP_KG: f32 = 50.0;
/// Most drops of one cache.
pub const MAX_CACHE_DROPS: usize = 8;

/// One kind of salvage cache, as the file defines it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SalvageCacheDef {
    /// Stable snake_case key.
    pub name: String,
    /// Name shown to the player.
    pub display_name: String,
    /// Material the crate is drawn of (a solid).
    pub crate_material: String,
    /// What it holds: material names and masses, kg.
    pub drops: Vec<(String, f32)>,
}

impl SalvageCacheDef {
    fn check(&self) -> Result<(), String> {
        let n = &self.name;
        if !is_snake_case(n) {
            return Err(format!("name `{n}` is not snake_case"));
        }
        if self.display_name.trim().is_empty() {
            return Err(format!("{n}.display_name is empty"));
        }
        if self.drops.is_empty() {
            return Err(format!("{n} holds nothing"));
        }
        if self.drops.len() > MAX_CACHE_DROPS {
            return Err(format!(
                "{n} holds more than {MAX_CACHE_DROPS} kinds of material"
            ));
        }
        for (material, kg) in &self.drops {
            if !(kg.is_finite() && *kg > 0.0 && *kg <= MAX_CACHE_DROP_KG) {
                return Err(format!(
                    "{n}: the drop of `{material}` must be above 0 and at most \
                     {MAX_CACHE_DROP_KG} kg, got {kg}"
                ));
            }
        }
        Ok(())
    }
}

/// A cache with its materials resolved to ids and its masses in milligrams.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedSalvageCache {
    /// What the file says.
    pub def: SalvageCacheDef,
    /// Material of the crate itself.
    pub crate_material: MaterialId,
    /// What it gives, in the order of the file: material and mass in mg.
    pub drops: Vec<(MaterialId, u64)>,
}

impl ResolvedSalvageCache {
    /// The mass it gives in total, mg.
    pub fn total_mg(&self) -> u64 {
        self.drops.iter().map(|(_, mg)| *mg).sum()
    }
}

/// Contents of `salvage_caches.ron`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CachesFile {
    caches: Vec<SalvageCacheDef>,
}

/// Errors loading the salvage caches.
#[derive(Debug, Error)]
pub enum SalvageCacheError {
    /// Reading or parsing the file failed.
    #[error(transparent)]
    Data(#[from] DataError),
    /// A value is out of its range or names an unknown material.
    #[error("{} (salvage caches): {message}", file.display())]
    Invalid {
        /// The file.
        file: PathBuf,
        /// What is wrong.
        message: String,
    },
}

/// The salvage caches, in the order of the file.
#[derive(Clone, Debug, PartialEq)]
pub struct SalvageCacheRegistry {
    defs: Vec<SalvageCacheDef>,
}

impl SalvageCacheRegistry {
    /// Parses and validates RON text (`origin` only names the file in errors).
    pub fn parse(text: &str, origin: &Path) -> Result<Self, SalvageCacheError> {
        let file: CachesFile = ron::from_str(text).map_err(|source| DataError::Parse {
            path: origin.to_path_buf(),
            source: Box::new(source),
        })?;
        let invalid = |message| SalvageCacheError::Invalid {
            file: origin.to_path_buf(),
            message,
        };
        let defs = file.caches;
        if defs.is_empty() {
            return Err(invalid("no cache is defined".to_owned()));
        }
        for (i, def) in defs.iter().enumerate() {
            def.check().map_err(invalid)?;
            if defs[..i].iter().any(|d| d.name == def.name) {
                return Err(invalid(format!("`{}` is defined twice", def.name)));
            }
        }
        Ok(Self { defs })
    }

    /// Loads and parses a cache file (its materials are resolved by
    /// [`SalvageCacheRegistry::resolve`]).
    pub fn load_file(path: &Path) -> Result<Self, SalvageCacheError> {
        let text = std::fs::read_to_string(path).map_err(|source| DataError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::parse(&text, path)
    }

    /// Loads `salvage_caches.ron` of the active data pack.
    pub fn load_bundled() -> Result<Self, SalvageCacheError> {
        Self::load_file(&crate::data_path("salvage_caches.ron"))
    }

    /// Resolves the materials of every cache, in file order: the crate must be a solid and every
    /// drop a material the registry has.
    pub fn resolve(
        &self,
        materials: &MaterialRegistry,
    ) -> Result<Vec<ResolvedSalvageCache>, SalvageCacheError> {
        let file = crate::data_path("salvage_caches.ron");
        let invalid = |message: String| SalvageCacheError::Invalid {
            file: file.clone(),
            message,
        };
        self.defs
            .iter()
            .map(|def| {
                let crate_material = materials.id_of(&def.crate_material).ok_or_else(|| {
                    invalid(format!("unknown crate material `{}`", def.crate_material))
                })?;
                match materials.get(crate_material) {
                    Some(m) if m.phase == Phase::Solid => {}
                    _ => {
                        return Err(invalid(format!(
                            "`{}` is no solid, so it cannot be the crate",
                            def.crate_material
                        )));
                    }
                }
                let drops = def
                    .drops
                    .iter()
                    .map(|(name, kg)| {
                        let id = materials
                            .id_of(name)
                            .ok_or_else(|| invalid(format!("unknown drop material `{name}`")))?;
                        // Exact in milligrams, rounded once.
                        let mg = (f64::from(*kg) * 1.0e6).round() as u64;
                        Ok((id, mg.max(1)))
                    })
                    .collect::<Result<Vec<(MaterialId, u64)>, SalvageCacheError>>()?;
                Ok(ResolvedSalvageCache {
                    def: def.clone(),
                    crate_material,
                    drops,
                })
            })
            .collect()
    }

    /// The cache at `index`.
    pub fn get(&self, index: usize) -> Option<&SalvageCacheDef> {
        self.defs.get(index)
    }

    /// The index of the cache called `name`.
    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.defs.iter().position(|d| d.name == name)
    }

    /// The caches in the order of the file.
    pub fn iter(&self) -> impl Iterator<Item = &SalvageCacheDef> {
        self.defs.iter()
    }

    /// Number of caches (at least one).
    pub fn len(&self) -> usize {
        self.defs.len()
    }

    /// Whether there is none (never for a loaded registry).
    pub fn is_empty(&self) -> bool {
        self.defs.is_empty()
    }
}

/// Which kind of cache ruin `key` holds: a pure function of the key, so the same ruin of the same
/// world always holds the same crate.
pub fn kind_for_key(key: u64, kinds: usize) -> usize {
    if kinds == 0 {
        return 0;
    }
    // The mixed key of a ruin is already well spread; the multiply keeps the low bits from
    // lining up with the ruins' grid.
    let mixed = key.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    (mixed >> 32) as usize % kinds
}
