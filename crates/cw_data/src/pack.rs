//! Data packs: a directory whose files replace those of `assets/data`, so that one engine runs
//! several games (`claudeworld --pack packs/earth_2100`).
//!
//! A pack mirrors the layout of `assets/data` and holds only what it changes: a data path such as
//! `climate.ron` or `materials/resources.ron` is looked up in the pack first and in `assets/data`
//! after that. A file replaces the bundled one as a whole; entries are not merged. An optional
//! `pack.ron` ([`PackManifest`]) names the pack.
//!
//! The pack of a process is chosen once ([`DataPack::activate`]), before any data is loaded. Every
//! `load_bundled` of this crate then reads through it, whichever crate calls it, so that the
//! world generator, the simulation and the renderer cannot disagree about the data.

use crate::error::DataError;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use thiserror::Error;

/// File name of the manifest in a pack directory.
pub const MANIFEST_FILE: &str = "pack.ron";
/// The directory of `assets/data` that is read as a whole: a pack may add files to it.
const MATERIALS: &str = "materials";
/// Files a pack may add at its root though `assets/data` has none.
const PACK_ONLY: [&str; 3] = [
    MANIFEST_FILE,
    crate::dem::TERRAIN_DEM_FILE,
    crate::roads::ROADS_FILE,
];

/// The pack this process loads its data through.
static ACTIVE: OnceLock<DataPack> = OnceLock::new();

/// What a pack says about itself (`pack.ron`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackManifest {
    /// Stable key, lowercase snake_case.
    pub name: String,
    /// Human-readable name.
    pub display_name: String,
    /// What the pack changes, in a sentence or two.
    pub description: String,
    /// Who made the [map](crate::map) of the pack; shown below it unless empty.
    #[serde(default)]
    pub map_credit: String,
}

impl PackManifest {
    fn validate(&self) -> Result<(), String> {
        if !crate::machine::is_snake_case(&self.name) {
            return Err(format!(
                "name must be non-empty snake_case, got `{}`",
                self.name
            ));
        }
        for (label, text) in [
            ("display_name", &self.display_name),
            ("description", &self.description),
        ] {
            if text.trim().is_empty() {
                return Err(format!("empty {label}"));
            }
        }
        Ok(())
    }
}

/// Errors opening a data pack.
#[derive(Debug, Error)]
pub enum PackError {
    /// The pack directory does not exist or is not a directory.
    #[error("data pack {} is not a directory", dir.display())]
    NotADirectory {
        /// The path that was given.
        dir: PathBuf,
    },
    /// Reading the directory, or reading or parsing the manifest, failed.
    #[error(transparent)]
    Data(#[from] DataError),
    /// The manifest failed validation.
    #[error("{}: {message}", file.display())]
    BadManifest {
        /// The manifest.
        file: PathBuf,
        /// What is wrong.
        message: String,
    },
    /// A pack was chosen before, or data was loaded already.
    #[error("a data pack must be chosen once, before any data is loaded")]
    AlreadyActive,
}

/// Where data files come from: `assets/data`, overlaid by a pack directory if there is one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DataPack {
    dir: Option<PathBuf>,
    manifest: Option<PackManifest>,
}

impl DataPack {
    /// Opens the pack in `pack_dir` (none: the bundled data alone) and checks its manifest if it
    /// has one. Data files that replace nothing are reported in the log: they are likely misnamed.
    pub fn open(pack_dir: Option<&Path>) -> Result<Self, PackError> {
        let Some(dir) = pack_dir else {
            return Ok(Self::default());
        };
        if !dir.is_dir() {
            return Err(PackError::NotADirectory {
                dir: dir.to_path_buf(),
            });
        }
        let file = dir.join(MANIFEST_FILE);
        let manifest = if file.exists() {
            let manifest: PackManifest = read_ron(&file)?;
            manifest
                .validate()
                .map_err(|message| PackError::BadManifest { file, message })?;
            Some(manifest)
        } else {
            None
        };
        let pack = Self {
            dir: Some(dir.to_path_buf()),
            manifest,
        };
        for rel in pack.unused_files()? {
            tracing::warn!(file = %rel.display(), "this file of the data pack replaces nothing");
        }
        Ok(pack)
    }

    /// The manifest, if the pack has one.
    pub fn manifest(&self) -> Option<&PackManifest> {
        self.manifest.as_ref()
    }

    /// The file behind the data path `rel` (relative to `assets/data`, such as `climate.ron`): the
    /// pack's if it has one, else the bundled one.
    pub fn resolve(&self, rel: &str) -> PathBuf {
        (self.dir.iter().map(|dir| dir.join(rel)))
            .find(|path| path.is_file())
            .unwrap_or_else(|| bundled_dir().join(rel))
    }

    /// The RON files of the data directory `rel`, in the order of their names: the bundled ones,
    /// those of the pack in place of the ones of the same name, and those only the pack has.
    pub fn resolve_dir(&self, rel: &str) -> Result<Vec<PathBuf>, DataError> {
        let mut files: BTreeMap<OsString, PathBuf> = BTreeMap::new();
        let overlay = (self.dir.iter().map(|dir| dir.join(rel))).filter(|dir| dir.is_dir());
        for dir in std::iter::once(bundled_dir().join(rel)).chain(overlay) {
            for path in ron_files(&dir)? {
                if let Some(name) = path.file_name() {
                    files.insert(name.to_owned(), path);
                }
            }
        }
        Ok(files.into_values().collect())
    }

    /// Makes this the pack every `load_bundled` of the process reads through. Call it at startup:
    /// it fails once data was loaded.
    pub fn activate(self) -> Result<(), PackError> {
        ACTIVE.set(self).map_err(|_| PackError::AlreadyActive)
    }

    /// The RON files of the pack, relative to it, that no loader will ask for.
    fn unused_files(&self) -> Result<Vec<PathBuf>, DataError> {
        let Some(root) = &self.dir else {
            return Ok(Vec::new());
        };
        let mut files = ron_files(root)?;
        for entry in std::fs::read_dir(root).map_err(io(root))? {
            let path = entry.map_err(io(root))?.path();
            if path.is_dir() {
                files.extend(ron_files(&path)?);
            }
        }
        let mut unused: Vec<PathBuf> = (files.iter())
            .filter_map(|path| path.strip_prefix(root).ok())
            .filter(|rel| {
                !PACK_ONLY.iter().any(|name| *rel == Path::new(name))
                    && !rel.starts_with(MATERIALS)
                    && !bundled_dir().join(rel).is_file()
            })
            .map(Path::to_path_buf)
            .collect();
        unused.sort();
        Ok(unused)
    }
}

/// The pack this process loads its data through; the bundled data alone unless
/// [`DataPack::activate`] was called before.
pub fn active() -> &'static DataPack {
    ACTIVE.get_or_init(DataPack::default)
}

/// The file behind the data path `rel` in the active pack (see [`DataPack::resolve`]).
pub fn data_path(rel: &str) -> PathBuf {
    active().resolve(rel)
}

/// Reads and parses one RON file.
pub fn read_ron<T: DeserializeOwned>(path: &Path) -> Result<T, DataError> {
    let text = std::fs::read_to_string(path).map_err(io(path))?;
    ron::from_str(&text).map_err(|source| DataError::Parse {
        path: path.to_path_buf(),
        source: Box::new(source),
    })
}

fn bundled_dir() -> PathBuf {
    crate::assets_dir().join("data")
}

fn io(path: &Path) -> impl Fn(std::io::Error) -> DataError {
    let path = path.to_path_buf();
    move |source| DataError::Io {
        path: path.clone(),
        source,
    }
}

/// The `*.ron` files directly in `dir`, sorted.
pub(crate) fn ron_files(dir: &Path) -> Result<Vec<PathBuf>, DataError> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(io(dir))? {
        let path = entry.map_err(io(dir))?.path();
        if path.extension().is_some_and(|e| e == "ron") {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animal::AnimalRegistry;
    use crate::{MachineRegistry, MaterialRegistry, StructureRegistry};

    const MANIFEST: &str = r#"(name: "test_pack", display_name: "Test", description: "A test.")"#;

    /// An empty pack directory of its own for each test.
    fn pack_dir(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cw_pack_{test}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(MATERIALS)).expect("dir");
        dir
    }

    fn write(dir: &Path, rel: &str, text: &str) {
        std::fs::write(dir.join(rel), text).expect("write");
    }

    #[test]
    fn a_file_of_the_pack_wins_and_a_missing_one_falls_back() {
        let dir = pack_dir("overlay");
        write(&dir, MANIFEST_FILE, MANIFEST);
        let kiln = MachineRegistry::load_file(&bundled_dir().join("machines.ron"))
            .expect("bundled")
            .get("kiln")
            .cloned()
            .expect("kiln");
        write(
            &dir,
            "machines.ron",
            &ron::to_string(&vec![kiln]).expect("text"),
        );
        let pack = DataPack::open(Some(&dir)).expect("pack");
        assert_eq!(pack.manifest().expect("manifest").name, "test_pack");
        assert_eq!(pack.resolve("machines.ron"), dir.join("machines.ron"));
        let machines = MachineRegistry::load_file(&pack.resolve("machines.ron")).expect("loads");
        assert_eq!(machines.len(), 1);
        for rel in ["climate.ron", "materials/resources.ron"] {
            let path = pack.resolve(rel);
            assert_eq!(path, bundled_dir().join(rel));
            assert!(path.is_file());
        }
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    #[test]
    fn material_files_are_replaced_and_added_by_name() {
        let dir = pack_dir("materials");
        write(&dir, "materials/air.ron", "[]");
        write(&dir, "materials/zz_new.ron", "[]");
        let bundled = DataPack::default().resolve_dir(MATERIALS).expect("bundled");
        let pack = DataPack::open(Some(&dir)).expect("pack");
        let files = pack.resolve_dir(MATERIALS).expect("files");
        assert_eq!(files.len(), bundled.len() + 1);
        assert!(files.contains(&dir.join("materials/air.ron")));
        assert!(files.contains(&dir.join("materials/zz_new.ron")));
        assert!(files.contains(&bundled_dir().join("materials/rocks.ron")));
        // The replaced file is really gone: nothing defines air any more.
        assert!(matches!(
            MaterialRegistry::load_files(&files, &dir),
            Err(DataError::MissingAir { .. })
        ));
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    #[test]
    fn a_missing_directory_and_a_bad_manifest_are_clean_errors() {
        let dir = pack_dir("errors");
        for not_a_dir in [dir.join("nope"), dir.join("file.ron")] {
            write(&dir, "file.ron", "[]");
            let e = DataPack::open(Some(&not_a_dir)).expect_err("no directory");
            assert!(matches!(e, PackError::NotADirectory { .. }), "{e}");
            assert!(e.to_string().contains("is not a directory"));
        }
        write(&dir, MANIFEST_FILE, "(name: ");
        let e = DataPack::open(Some(&dir)).expect_err("broken");
        assert!(matches!(e, PackError::Data(DataError::Parse { .. })), "{e}");
        for (from, to, label) in [
            ("test_pack", "Test Pack", "snake_case"),
            ("\"Test\"", "\" \"", "display_name"),
            ("A test.", "", "description"),
        ] {
            write(&dir, MANIFEST_FILE, &MANIFEST.replace(from, to));
            let e = DataPack::open(Some(&dir)).expect_err(label);
            assert!(matches!(e, PackError::BadManifest { .. }), "{e}");
            assert!(e.to_string().contains(label), "{e}");
        }
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    #[test]
    fn no_pack_is_the_bundled_data_and_a_misnamed_file_is_noticed() {
        let none = DataPack::open(None).expect("none");
        assert_eq!(none, DataPack::default());
        assert_eq!(none.resolve("tools.ron"), bundled_dir().join("tools.ron"));
        let dir = pack_dir("misnamed");
        write(&dir, "climates.ron", "()");
        write(&dir, "climate.ron", "()");
        // The manifest is optional.
        let pack = DataPack::open(Some(&dir)).expect("pack");
        assert!(pack.manifest().is_none());
        assert_eq!(
            pack.unused_files().expect("files"),
            [Path::new("climates.ron")]
        );
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    #[test]
    fn the_example_pack_overrides_the_climate_the_ruins_and_the_machines() {
        let root = crate::assets_dir().join("../packs/earth_2100");
        let pack = DataPack::open(Some(&root)).expect("pack");
        assert_eq!(pack.manifest().expect("manifest").name, "earth_2100");
        assert_eq!(pack.unused_files().expect("files"), Vec::<PathBuf>::new());
        assert_eq!(pack.resolve("climate.ron"), root.join("climate.ron"));
        let materials = MaterialRegistry::load_bundled().expect("materials");
        let density = |path: &Path| {
            let ruins = StructureRegistry::load_file(path, &materials).expect("structures");
            assert!(ruins.enabled);
            ruins.rules.iter().map(|r| r.density_per_km2).sum::<f32>()
        };
        let here = pack.resolve("structures.ron");
        assert_eq!(here, root.join("structures.ron"));
        let ratio = density(&here) / density(&bundled_dir().join("structures.ron"));
        assert!((2.5..=3.5).contains(&ratio), "{ratio} times the ruins");
        assert_eq!(
            pack.resolve("machines.ron"),
            bundled_dir().join("machines.ron")
        );
    }

    #[test]
    fn the_tuscany_pack_has_real_terrain_real_ruins_and_guards() {
        let root = crate::assets_dir().join("../packs/tuscany_2100");
        let pack = DataPack::open(Some(&root)).expect("pack");
        let manifest = pack.manifest().expect("manifest");
        assert_eq!(manifest.name, "tuscany_2100");
        assert!(pack.resolve(crate::MAP_FILE).is_file());
        assert!(manifest.map_credit.contains("OpenStreetMap"));
        assert_eq!(pack.unused_files().expect("files"), Vec::<PathBuf>::new());
        let dem = crate::DemRaster::load_file(&pack.resolve(crate::TERRAIN_DEM_FILE)).expect("dem");
        assert_eq!(dem.spec.size_m, (4000.0, 4000.0));
        let top = dem.elevations_m().into_iter().fold(f32::MIN, f32::max);
        assert!((360.0..=368.0).contains(&top), "{top} m");
        let materials = MaterialRegistry::load_bundled().expect("materials");
        let ruins = StructureRegistry::load_file(&pack.resolve("structures.ron"), &materials);
        assert!(ruins.expect("structures").pinned.len() >= 200);
        let animals = AnimalRegistry::load_file(&pack.resolve("animals.ron")).expect("animals");
        assert!(animals.species().iter().any(|s| s.ruin_patrol_count > 0));
        // A pack without the file keeps the procedural relief.
        assert!(
            !DataPack::default()
                .resolve(crate::TERRAIN_DEM_FILE)
                .exists()
        );
    }

    #[test]
    fn only_the_example_pack_sends_machines_to_the_ruins() {
        let root = crate::assets_dir().join("../packs/earth_2100");
        let pack = DataPack::open(Some(&root)).expect("pack");
        let load = |path: &Path| AnimalRegistry::load_file(path).expect("animals");
        let here = load(&pack.resolve("animals.ron"));
        let bundled = load(&bundled_dir().join("animals.ron"));
        assert!(bundled.species().iter().all(|s| s.ruin_patrol_count == 0));
        let hound = here.get(here.id_of("stalker_hound").expect("hound"));
        assert!(hound.expect("species").ruin_patrol_count > 0);
        // Otherwise the pack's copy has not drifted from the bundled species.
        let mut disarmed = here.species().to_vec();
        for s in &mut disarmed {
            s.ruin_patrol_count = 0;
        }
        assert_eq!(disarmed, bundled.species());
    }

    #[test]
    fn a_pack_cannot_be_chosen_after_data_was_loaded() {
        assert_eq!(active(), &DataPack::default());
        let e = DataPack::default().activate().expect_err("too late");
        assert!(matches!(e, PackError::AlreadyActive));
    }
}
