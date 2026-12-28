//! Real-world terrain of a data pack (`terrain_dem.ron`): a digital elevation model as a 16-bit
//! grayscale PNG, and how it maps to metres.
//!
//! A pack without the file keeps the procedural relief. `scripts/fetch_region.py` writes both
//! files for any place on Earth.

use crate::pack::{data_path, read_ron};
use serde::Deserialize;
use std::fs::File;
use std::io::BufReader;
use std::path::{Component, Path, PathBuf};
use thiserror::Error;

/// File name of the elevation model in a data pack.
pub const TERRAIN_DEM_FILE: &str = "terrain_dem.ron";
/// Largest edge of the heightmap, pixels.
pub const MAX_DEM_PIXELS: u32 = 8192;
/// Largest amplitude of the relief added between the pixels, m.
pub const MAX_DEM_DETAIL_M: f32 = 10.0;

/// Errors of the elevation data.
#[derive(Debug, Error)]
pub enum DemError {
    /// `terrain_dem.ron` could not be read or parsed.
    #[error(transparent)]
    Data(#[from] crate::DataError),
    /// `terrain_dem.ron` holds an unusable value.
    #[error("{}: {message}", path.display())]
    BadSpec {
        /// The offending file.
        path: PathBuf,
        /// What is wrong.
        message: String,
    },
    /// The heightmap could not be opened.
    #[error("cannot read {}: {source}", path.display())]
    Io {
        /// The heightmap.
        path: PathBuf,
        /// Underlying error.
        source: std::io::Error,
    },
    /// The heightmap is not a valid PNG.
    #[error("cannot decode {}: {source}", path.display())]
    Decode {
        /// The heightmap.
        path: PathBuf,
        /// Underlying error.
        source: png::DecodingError,
    },
    /// The heightmap is a PNG of the wrong kind or size.
    #[error("{}: {message}", path.display())]
    BadImage {
        /// The heightmap.
        path: PathBuf,
        /// What is wrong.
        message: String,
    },
}

/// The contents of `terrain_dem.ron`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerrainDem {
    /// The heightmap, a 16-bit grayscale PNG, relative to the directory of this file. Its first
    /// row is the north edge, its first column the west edge.
    pub image: String,
    /// Ground extent of the image `(x, z)`, m. A new world takes this size.
    pub size_m: (f32, f32),
    /// Real elevation of a black pixel, m above the sea.
    pub min_m: f32,
    /// Real elevation of a white pixel, m above the sea.
    pub max_m: f32,
    /// Height of the sea in a new world, m: real 0 m comes to lie there.
    pub sea_level_m: f32,
    /// Steps of erosion run on the terrain. Real terrain is eroded already.
    #[serde(default)]
    pub erosion_passes: u32,
    /// Amplitude of the procedural relief added between the pixels of the heightmap, m.
    #[serde(default)]
    pub detail_amplitude_m: f32,
}

impl TerrainDem {
    fn validate(&self) -> Result<(), String> {
        let inside = Path::new(&self.image)
            .components()
            .all(|c| matches!(c, Component::Normal(_)));
        if self.image.is_empty() || !inside {
            return Err(format!(
                "image must be a path inside the pack, got `{}`",
                self.image
            ));
        }
        // Comparisons with NaN are false, so a NaN is rejected too.
        let positive = |v: f32| v > 0.0 && v.is_finite();
        if !(positive(self.size_m.0) && positive(self.size_m.1)) {
            return Err(format!("size_m must be positive, got {:?}", self.size_m));
        }
        if !(self.min_m.is_finite() && self.max_m.is_finite() && self.min_m < self.max_m) {
            return Err(format!(
                "min_m must be below max_m, got {} and {}",
                self.min_m, self.max_m
            ));
        }
        if !positive(self.sea_level_m) {
            return Err(format!(
                "sea_level_m must be positive, got {}",
                self.sea_level_m
            ));
        }
        if !(0.0..=MAX_DEM_DETAIL_M).contains(&self.detail_amplitude_m) {
            return Err(format!(
                "detail_amplitude_m must be within [0, {MAX_DEM_DETAIL_M}], got {}",
                self.detail_amplitude_m
            ));
        }
        Ok(())
    }
}

/// An elevation model with its decoded heightmap.
#[derive(Clone, Debug, PartialEq)]
pub struct DemRaster {
    /// The data it was loaded from.
    pub spec: TerrainDem,
    /// Size of the heightmap `(columns, rows)`, pixels.
    pub pixels: (usize, usize),
    /// Raw samples, row by row from the north-west corner.
    pub samples: Vec<u16>,
}

impl DemRaster {
    /// Loads a `terrain_dem.ron` and the heightmap it names.
    pub fn load_file(path: &Path) -> Result<Self, DemError> {
        let spec: TerrainDem = read_ron(path)?;
        spec.validate().map_err(|message| DemError::BadSpec {
            path: path.to_path_buf(),
            message,
        })?;
        let image = path.with_file_name(&spec.image);
        let (pixels, samples) = read_gray16(&image)?;
        Ok(Self {
            spec,
            pixels,
            samples,
        })
    }

    /// The elevation model of the active [data pack](crate::pack), if it has one.
    pub fn load_active() -> Result<Option<Self>, DemError> {
        let path = data_path(TERRAIN_DEM_FILE);
        path.is_file().then(|| Self::load_file(&path)).transpose()
    }

    /// Real elevation of every pixel, m above the sea, in the order of [`Self::samples`].
    pub fn elevations_m(&self) -> Vec<f32> {
        let (lo, span) = (self.spec.min_m, self.spec.max_m - self.spec.min_m);
        (self.samples.iter())
            .map(|&s| lo + f32::from(s) / f32::from(u16::MAX) * span)
            .collect()
    }

    /// A stable hash (FNV-1a) of everything that shapes the terrain, never 0. It tells whether a
    /// cached world plan was made from this model.
    pub fn fingerprint(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325_u64;
        let mut eat = |word: u64| h = (h ^ word).wrapping_mul(0x0000_0100_0000_01b3);
        let s = &self.spec;
        for v in [
            s.size_m.0,
            s.size_m.1,
            s.min_m,
            s.max_m,
            s.detail_amplitude_m,
        ] {
            eat(u64::from(v.to_bits()));
        }
        eat(u64::from(s.erosion_passes));
        eat(self.pixels.0 as u64);
        for &v in &self.samples {
            eat(u64::from(v));
        }
        h.max(1)
    }
}

/// Size and samples of a 16-bit grayscale PNG.
fn read_gray16(path: &Path) -> Result<((usize, usize), Vec<u16>), DemError> {
    let decode = |source| DemError::Decode {
        path: path.to_path_buf(),
        source,
    };
    let bad = |message: String| DemError::BadImage {
        path: path.to_path_buf(),
        message,
    };
    let file = File::open(path).map_err(|source| DemError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut reader = png::Decoder::new(BufReader::new(file))
        .read_info()
        .map_err(decode)?;
    let info = reader.info();
    let (w, h, kind) = (info.width, info.height, (info.color_type, info.bit_depth));
    if kind != (png::ColorType::Grayscale, png::BitDepth::Sixteen) {
        return Err(bad(format!("must be 16-bit grayscale, got {kind:?}")));
    }
    if !(2..=MAX_DEM_PIXELS).contains(&w) || !(2..=MAX_DEM_PIXELS).contains(&h) {
        return Err(bad(format!(
            "each edge must be 2 to {MAX_DEM_PIXELS} pixels, got {w} x {h}"
        )));
    }
    let mut bytes = vec![0; w as usize * h as usize * 2];
    reader.next_frame(&mut bytes).map_err(decode)?;
    let samples = bytes
        .chunks_exact(2)
        .map(|b| u16::from_be_bytes([b[0], b[1]]))
        .collect();
    Ok(((w as usize, h as usize), samples))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: &str = r#"(image: "h.png", size_m: (300.0, 200.0), min_m: -50.0, max_m: 150.0, sea_level_m: 80.0)"#;

    fn dir(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cw_dem_{test}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        dir
    }

    fn write_png(path: &Path, (w, h): (u32, u32), depth: png::BitDepth, bytes: &[u8]) {
        let mut e = png::Encoder::new(File::create(path).expect("file"), w, h);
        e.set_color(png::ColorType::Grayscale);
        e.set_depth(depth);
        let mut writer = e.write_header().expect("header");
        writer.write_image_data(bytes).expect("pixels");
    }

    fn write_gray16(path: &Path, size: (u32, u32), samples: &[u16]) {
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_be_bytes()).collect();
        write_png(path, size, png::BitDepth::Sixteen, &bytes);
    }

    #[test]
    fn sixteen_bit_samples_scale_to_metres() {
        let dir = dir("scale");
        write_gray16(
            &dir.join("h.png"),
            (3, 2),
            &[0, 65535, 256, 1, 13107, 32768],
        );
        let file = dir.join(TERRAIN_DEM_FILE);
        std::fs::write(&file, SPEC).expect("write");
        let dem = DemRaster::load_file(&file).expect("dem");
        assert_eq!(dem.pixels, (3, 2));
        // Both bytes count, high byte first.
        assert_eq!(dem.samples, [0, 65535, 256, 1, 13107, 32768]);
        let m = dem.elevations_m();
        assert_eq!((m[0], m[1]), (-50.0, 150.0));
        assert!((m[4] + 10.0).abs() < 1e-3, "{}", m[4]);
        assert_eq!(
            (dem.spec.erosion_passes, dem.spec.detail_amplitude_m),
            (0, 0.0)
        );
        // The fingerprint follows the pixels and the scale.
        let mut other = dem.clone();
        other.samples[3] = 2;
        assert_ne!(other.fingerprint(), dem.fingerprint());
        let mut other = dem.clone();
        other.spec.max_m = 151.0;
        assert_ne!(other.fingerprint(), dem.fingerprint());
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    #[test]
    fn unusable_specs_and_images_are_clean_errors() {
        let dir = dir("errors");
        let file = dir.join(TERRAIN_DEM_FILE);
        let load = |text: &str| {
            std::fs::write(&file, text).expect("write");
            DemRaster::load_file(&file).expect_err(text).to_string()
        };
        for (from, to, expect) in [
            ("h.png", "../h.png", "image"),
            ("300.0", "0.0", "size_m"),
            ("-50.0", "500.0", "min_m"),
            ("80.0", "-1.0", "sea_level_m"),
            (
                "80.0",
                "80.0, detail_amplitude_m: 99.0",
                "detail_amplitude_m",
            ),
            ("80.0", "80.0, colour: 1", "terrain_dem.ron"),
            ("h.png", "h.png", "h.png"),
        ] {
            let e = load(&SPEC.replacen(from, to, 1));
            assert!(e.contains(expect), "`{e}` should mention `{expect}`");
        }
        write_png(&dir.join("h.png"), (2, 2), png::BitDepth::Eight, &[0; 4]);
        assert!(load(SPEC).contains("16-bit grayscale"));
        std::fs::write(dir.join("h.png"), b"no image").expect("write");
        assert!(load(SPEC).contains("cannot decode"));
        std::fs::remove_dir_all(&dir).expect("clean up");
    }
}
