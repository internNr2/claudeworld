//! The map image of a data pack (`map.png`): a picture of the whole world seen from above, such as
//! the street map of a real region, for the minimap.
//!
//! Its first row is the north edge of the world (`z = 0`) and its first column the west edge
//! (`x = 0`), as in the heightmap of [`crate::dem`]. `scripts/fetch_region.py` writes both for the
//! same square of the Earth. Who made the map is named by `map_credit` in `pack.ron`.

use crate::pack::data_path;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// File name of the map image in a data pack.
pub const MAP_FILE: &str = "map.png";
/// Largest edge of the map image, pixels.
pub const MAX_MAP_PIXELS: u32 = 4096;

/// Errors of the map image.
#[derive(Debug, Error)]
pub enum MapError {
    /// The image could not be opened.
    #[error("cannot read {}: {source}", path.display())]
    Io {
        /// The image.
        path: PathBuf,
        /// Underlying error.
        source: std::io::Error,
    },
    /// The image is not a valid PNG.
    #[error("cannot decode {}: {source}", path.display())]
    Decode {
        /// The image.
        path: PathBuf,
        /// Underlying error.
        source: png::DecodingError,
    },
    /// The image is a PNG of the wrong kind or size.
    #[error("{}: {message}", path.display())]
    BadImage {
        /// The image.
        path: PathBuf,
        /// What is wrong.
        message: String,
    },
}

/// A decoded map image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapImage {
    /// Columns and rows.
    pub pixels: (usize, usize),
    /// Three sRGB bytes per pixel, row by row from the north-west corner.
    pub rgb: Vec<u8>,
}

impl MapImage {
    /// Loads an 8-bit RGB PNG.
    pub fn load_file(path: &Path) -> Result<Self, MapError> {
        let decode = |source| MapError::Decode {
            path: path.to_path_buf(),
            source,
        };
        let bad = |message: String| MapError::BadImage {
            path: path.to_path_buf(),
            message,
        };
        let file = File::open(path).map_err(|source| MapError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let mut reader = png::Decoder::new(BufReader::new(file))
            .read_info()
            .map_err(decode)?;
        let info = reader.info();
        let (w, h, kind) = (info.width, info.height, (info.color_type, info.bit_depth));
        if kind != (png::ColorType::Rgb, png::BitDepth::Eight) {
            return Err(bad(format!("must be 8-bit RGB, got {kind:?}")));
        }
        if !(2..=MAX_MAP_PIXELS).contains(&w) || !(2..=MAX_MAP_PIXELS).contains(&h) {
            return Err(bad(format!(
                "each edge must be 2 to {MAX_MAP_PIXELS} pixels, got {w} x {h}"
            )));
        }
        let mut rgb = vec![0; w as usize * h as usize * 3];
        reader.next_frame(&mut rgb).map_err(decode)?;
        Ok(Self {
            pixels: (w as usize, h as usize),
            rgb,
        })
    }

    /// The map of the active [data pack](crate::pack), if it has one.
    pub fn load_active() -> Result<Option<Self>, MapError> {
        let path = data_path(MAP_FILE);
        path.is_file().then(|| Self::load_file(&path)).transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, color: png::ColorType, bytes: &[u8]) {
        let mut e = png::Encoder::new(File::create(path).expect("file"), 2, 2);
        e.set_color(color);
        e.set_depth(png::BitDepth::Eight);
        let mut writer = e.write_header().expect("header");
        writer.write_image_data(bytes).expect("pixels");
    }

    #[test]
    fn rows_run_from_the_top_and_other_images_are_clean_errors() {
        let dir = std::env::temp_dir().join(format!("cw_map_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join(MAP_FILE);
        let bytes: Vec<u8> = (0..12).collect();
        write(&file, png::ColorType::Rgb, &bytes);
        let map = MapImage::load_file(&file).expect("map");
        assert_eq!((map.pixels, map.rgb), ((2, 2), bytes));

        write(&file, png::ColorType::Grayscale, &[0; 4]);
        let e = MapImage::load_file(&file).expect_err("grey").to_string();
        assert!(e.contains("8-bit RGB"), "{e}");
        std::fs::write(&file, b"no image").expect("write");
        let e = MapImage::load_file(&file).expect_err("text").to_string();
        assert!(e.contains("cannot decode"), "{e}");
        std::fs::remove_dir_all(&dir).expect("clean up");
    }
}
