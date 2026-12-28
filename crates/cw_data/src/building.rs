//! Pieces of the modular building tool (`assets/data/building_pieces.ron`, R18 stage 2): walls,
//! slabs, stairs and roofs that are stamped into the world as voxels. The code knows a few shapes
//! and never names a piece; [`piece_voxels`] turns a definition into voxels.

use crate::error::DataError;
use crate::machine::is_snake_case;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Longest side of a piece, voxels.
pub const MAX_PIECE_VOXELS: u8 = 32;
/// Quarter turns until a piece lies as it did.
pub const QUARTER_TURNS: u8 = 4;

/// What fills the box of a piece. Before it is turned, x is its width, y its height, z its depth.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PieceShape {
    /// The whole box.
    Box,
    /// The box with a rectangular hole through its depth.
    Opening {
        /// Lower corner of the hole (x, y).
        min_voxels: (u8, u8),
        /// Width and height of the hole.
        size_voxels: (u8, u8),
    },
    /// A flight of stairs that climbs the full height towards +z.
    Stairs {
        /// Number of steps; divides the height and the depth.
        steps: u8,
        /// Thickness of the flight under each tread, more than the rise of a step.
        thickness_voxels: u8,
    },
    /// A pitch of 45 degrees that rises towards +z; the depth is the height.
    Slope {
        /// Vertical thickness, at least 2 (thinner ones hang together by edges only).
        thickness_voxels: u8,
    },
}

/// A piece of the building tool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildingPieceDef {
    /// Stable snake_case key.
    pub name: String,
    /// Name shown to the player.
    pub display_name: String,
    /// Box of the piece before it is turned: width, height and depth.
    pub size_voxels: (u8, u8, u8),
    /// Step of the horizontal grid the piece moves on.
    pub snap_voxels: u8,
    /// What fills the box.
    pub shape: PieceShape,
}

impl BuildingPieceDef {
    /// Edge of the square slot the piece turns in: its longer horizontal side, rounded up to
    /// [`BuildingPieceDef::snap_voxels`]. All four turns stay on the grid that way.
    pub fn slot_voxels(&self) -> i32 {
        let snap = i32::from(self.snap_voxels.max(1));
        let side = i32::from(self.size_voxels.0.max(self.size_voxels.2));
        (side + snap - 1) / snap * snap
    }

    /// Whether the voxel (within the box, before the turn) is filled.
    fn fills(&self, x: i32, y: i32, z: i32) -> bool {
        let (_, height, depth) = self.size_voxels;
        match self.shape {
            PieceShape::Box => true,
            PieceShape::Opening {
                min_voxels: (x0, y0),
                size_voxels: (w, h),
            } => {
                let within =
                    |v: i32, lo: u8, n: u8| (0..i32::from(n)).contains(&(v - i32::from(lo)));
                !(within(x, x0, w) && within(y, y0, h))
            }
            PieceShape::Stairs {
                steps,
                thickness_voxels,
            } => {
                let steps = i32::from(steps.max(1));
                let (rise, run) = (i32::from(height) / steps, i32::from(depth) / steps);
                let top = (z / run.max(1) + 1) * rise;
                (top - i32::from(thickness_voxels)..top).contains(&y)
            }
            PieceShape::Slope { thickness_voxels } => {
                (z..z + i32::from(thickness_voxels)).contains(&y)
            }
        }
    }

    fn validate(&self) -> Result<(), String> {
        let n = &self.name;
        if !is_snake_case(n) {
            return Err(format!("name `{n}` is not snake_case"));
        }
        if self.display_name.trim().is_empty() {
            return Err(format!("{n}.display_name is empty"));
        }
        let (width, height, depth) = self.size_voxels;
        for (field, v) in [
            ("size_voxels.0", width),
            ("size_voxels.1", height),
            ("size_voxels.2", depth),
            ("snap_voxels", self.snap_voxels),
        ] {
            if !(1..=MAX_PIECE_VOXELS).contains(&v) {
                return Err(format!(
                    "{n}.{field} must be within 1..={MAX_PIECE_VOXELS}, got {v}"
                ));
            }
        }
        match self.shape {
            PieceShape::Box => {}
            PieceShape::Opening {
                min_voxels: (x, y),
                size_voxels: (w, h),
            } => {
                let inside =
                    |lo: u8, n: u8, size: u8| n > 0 && u16::from(lo) + u16::from(n) <= size.into();
                if !(inside(x, w, width) && inside(y, h, height)) {
                    return Err(format!("the opening of {n} is empty or leaves its wall"));
                }
                if (w, h) == (width, height) {
                    return Err(format!("the opening of {n} leaves nothing of its wall"));
                }
            }
            PieceShape::Stairs {
                steps,
                thickness_voxels,
            } => {
                if steps == 0 || height % steps != 0 || depth % steps != 0 {
                    return Err(format!(
                        "{n}.steps must divide the height and the depth, got {steps}"
                    ));
                }
                if thickness_voxels <= height / steps {
                    return Err(format!(
                        "{n}.thickness_voxels must be more than the rise of a step, got {thickness_voxels}"
                    ));
                }
            }
            PieceShape::Slope { thickness_voxels } => {
                if height != depth {
                    return Err(format!(
                        "{n} must be as deep as it is high to rise at 45 degrees"
                    ));
                }
                if thickness_voxels < 2 {
                    return Err(format!(
                        "{n}.thickness_voxels must be at least 2, got {thickness_voxels}"
                    ));
                }
            }
        }
        Ok(())
    }
}

/// The voxels of `def` after `rot_quarter_turns` quarter turns, as offsets from the minimum corner
/// of its slot ([`BuildingPieceDef::slot_voxels`]), sorted by y, z and x. Turns count modulo four;
/// one of them carries +z to -x.
pub fn piece_voxels(def: &BuildingPieceDef, rot_quarter_turns: u8) -> Vec<[i32; 3]> {
    let (width, height, depth) = def.size_voxels;
    let last = def.slot_voxels() - 1;
    let mut out = Vec::new();
    for y in 0..i32::from(height) {
        for z in 0..i32::from(depth) {
            for x in 0..i32::from(width) {
                if def.fills(x, y, z) {
                    let turned = (0..rot_quarter_turns % QUARTER_TURNS)
                        .fold((x, z), |(x, z), _| (last - z, x));
                    out.push([turned.0, y, turned.1]);
                }
            }
        }
    }
    out.sort_unstable_by_key(|&[x, y, z]| (y, z, x));
    out
}

/// Contents of `building_pieces.ron`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PiecesFile {
    pieces: Vec<BuildingPieceDef>,
}

/// Errors loading the building pieces.
#[derive(Debug, Error)]
pub enum BuildingPiecesError {
    /// Reading or parsing the file failed.
    #[error(transparent)]
    Data(#[from] DataError),
    /// A value is out of its range.
    #[error("{} (building pieces): {message}", file.display())]
    Invalid {
        /// The file.
        file: PathBuf,
        /// What is wrong.
        message: String,
    },
}

/// The building pieces, in the order of the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildingPieceRegistry {
    defs: Vec<BuildingPieceDef>,
}

impl BuildingPieceRegistry {
    /// Parses and validates RON text (`origin` only names the file in errors).
    pub fn parse(text: &str, origin: &Path) -> Result<Self, BuildingPiecesError> {
        let file: PiecesFile = ron::from_str(text).map_err(|source| DataError::Parse {
            path: origin.to_path_buf(),
            source: Box::new(source),
        })?;
        let invalid = |message| BuildingPiecesError::Invalid {
            file: origin.to_path_buf(),
            message,
        };
        let defs = file.pieces;
        if defs.is_empty() {
            return Err(invalid("no piece is defined".to_owned()));
        }
        for (i, def) in defs.iter().enumerate() {
            def.validate().map_err(invalid)?;
            if defs[..i].iter().any(|d| d.name == def.name) {
                return Err(invalid(format!("`{}` is defined twice", def.name)));
            }
        }
        Ok(Self { defs })
    }

    /// Loads and validates a building pieces file.
    pub fn load_file(path: &Path) -> Result<Self, BuildingPiecesError> {
        let text = std::fs::read_to_string(path).map_err(|source| DataError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::parse(&text, path)
    }

    /// Loads `building_pieces.ron` of the active data pack.
    pub fn load_bundled() -> Result<Self, BuildingPiecesError> {
        Self::load_file(&crate::data_path("building_pieces.ron"))
    }

    /// The piece at `index`.
    pub fn get(&self, index: usize) -> Option<&BuildingPieceDef> {
        self.defs.get(index)
    }

    /// The index of the piece called `name`.
    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.defs.iter().position(|d| d.name == name)
    }

    /// The pieces in the order of the file.
    pub fn iter(&self) -> impl Iterator<Item = &BuildingPieceDef> {
        self.defs.iter()
    }

    /// Number of pieces (at least one).
    pub fn len(&self) -> usize {
        self.defs.len()
    }

    /// Whether there is none (never for a loaded registry).
    pub fn is_empty(&self) -> bool {
        self.defs.is_empty()
    }
}
