//! The minimap of a world: the map image of the data pack where it shows this world, else a shaded
//! relief drawn from the world plan. The panel itself is [`cw_ui::minimap`].

use cw_data::{DemRaster, MapImage};
use cw_ui::{MinimapData, MinimapMode};
use cw_worldgen::WorldPlan;
use egui::{Color32, ColorImage, TextureHandle, TextureOptions};
use winit::keyboard::KeyCode;

/// Cycles the minimap: local, whole world, hidden.
pub const MINIMAP_KEY: KeyCode = KeyCode::F2;
/// `--set minimap=0|1|2`: hidden, local (default) or the whole world at the start.
pub const MODE_KEY: &str = "minimap";
/// Edge of the relief map, pixels.
const RELIEF_PIXELS: usize = 256;
/// Largest edge of the picture the whole world is shown with, pixels: about the size it has on a
/// screen of two pixels per point, so that it does not flicker for want of mip levels.
const OVERVIEW_PIXELS: usize = 512;
/// Height differences are drawn this much steeper than they are.
const RELIEF_EXAGGERATION: f32 = 2.0;
/// Water this deep has the darkest blue, m.
const DEEP_WATER_M: f32 = 30.0;
/// Tints of the land by height above the sea, m and sRGB.
const LAND: [(f32, [f32; 3]); 5] = [
    (0.0, [176.0, 190.0, 142.0]),
    (40.0, [150.0, 176.0, 122.0]),
    (150.0, [196.0, 186.0, 136.0]),
    (350.0, [172.0, 146.0, 112.0]),
    (700.0, [236.0, 234.0, 230.0]),
];
const SHALLOWS: [f32; 3] = [150.0, 198.0, 216.0];
const DEEPS: [f32; 3] = [72.0, 126.0, 168.0];

/// The minimap of the open world.
pub struct Minimap {
    detail: ColorImage,
    textures: Option<[TextureHandle; 2]>,
    world_m: (f32, f32),
    sea_level_m: f32,
    credit: Option<String>,
    mode: MinimapMode,
}

impl Minimap {
    /// The minimap of the world of `plan`; `overrides` are the `--set` options.
    pub fn new(plan: &WorldPlan, overrides: &[(String, f32)]) -> Self {
        let cfg = plan.config();
        let pack_map = pack_map(cfg.size_m);
        let credit = (pack_map.is_some())
            .then(|| Some(cw_data::pack::active().manifest()?.map_credit.clone()))
            .flatten()
            .filter(|credit| !credit.is_empty());
        let mode = match crate::sim_hydro::override_value(overrides, MODE_KEY) {
            Some(v) if v < 0.5 => MinimapMode::Hidden,
            Some(v) if v > 1.5 => MinimapMode::Full,
            _ => MinimapMode::Local,
        };
        Self {
            detail: pack_map.unwrap_or_else(|| {
                relief_map(
                    cfg.size_m,
                    cfg.sea_level_m,
                    |x, z| plan.height_m(x, z),
                    |x, z| plan.water_level_m(x, z),
                )
            }),
            textures: None,
            world_m: cfg.size_m,
            sea_level_m: cfg.sea_level_m,
            credit,
            mode,
        }
    }

    /// Shows the next mode.
    pub fn cycle(&mut self) {
        self.mode = self.mode.next();
    }

    /// Draws the minimap for a camera; uploads its pictures the first time.
    pub fn ui(&mut self, ctx: &egui::Context, camera: &crate::camera::FlyCamera) {
        let detail = &mut self.detail;
        let [detail, overview] = self.textures.get_or_insert_with(|| {
            let detail = std::mem::take(detail);
            let mut small = detail.clone();
            while small.size[0].max(small.size[1]) > OVERVIEW_PIXELS {
                small = halved(&small);
            }
            [("minimap", detail), ("minimap overview", small)]
                .map(|(name, image)| ctx.load_texture(name, image, TextureOptions::LINEAR))
        });
        let at = camera.position_m;
        let texture = match self.mode {
            MinimapMode::Local => detail.id(),
            MinimapMode::Full | MinimapMode::Hidden => overview.id(),
        };
        cw_ui::minimap(
            ctx,
            &MinimapData {
                texture,
                world_m: self.world_m,
                player_m: (at.x as f32, at.z as f32),
                yaw_rad: camera.yaw,
                elevation_m: at.y as f32 - self.sea_level_m,
                mode: self.mode,
                credit: self.credit.as_deref(),
            },
        );
    }
}

/// The map of the data pack, if it has one that shows a world of `world_m`: a world made before the
/// pack was chosen keeps its own extent, and the map would lie.
fn pack_map(world_m: (f32, f32)) -> Option<ColorImage> {
    let map = MapImage::load_active()
        .map_err(|e| tracing::warn!("no map for the minimap: {e}"))
        .ok()??;
    let dem = DemRaster::load_active().ok()?;
    if dem.is_some_and(|dem| dem.spec.size_m != world_m) {
        tracing::warn!("the map of the data pack does not show this world");
        return None;
    }
    let (w, h) = map.pixels;
    Some(ColorImage::from_rgb([w, h], &map.rgb))
}

/// The mean of every 2 x 2 pixels.
fn halved(image: &ColorImage) -> ColorImage {
    let [w, h] = image.size;
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let pixels = (0..nw * nh)
        .map(|k| {
            let (i, j) = (2 * (k % nw), 2 * (k / nw));
            let mut sum = [0u32; 3];
            for (di, dj) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let p = image.pixels[(j + dj).min(h - 1) * w + (i + di).min(w - 1)];
                for (s, c) in sum.iter_mut().zip([p.r(), p.g(), p.b()]) {
                    *s += u32::from(c);
                }
            }
            let [r, g, b] = sum.map(|s| ((s + 2) / 4) as u8);
            Color32::from_rgb(r, g, b)
        })
        .collect();
    ColorImage::new([nw, nh], pixels)
}

/// A shaded relief of the world with its waters, north up, lit from the north-west as maps are.
/// `water_m` is the level of the water at a place, NaN or below the ground where it is dry.
fn relief_map(
    world_m: (f32, f32),
    sea_level_m: f32,
    height_m: impl Fn(f32, f32) -> f32,
    water_m: impl Fn(f32, f32) -> f32,
) -> ColorImage {
    let n = RELIEF_PIXELS;
    let (dx, dz) = (world_m.0 / n as f32, world_m.1 / n as f32);
    let light = cw_core::glam::Vec3::new(-1.0, 1.4, -1.0).normalize();
    let mix = |a: [f32; 3], b: [f32; 3], t: f32| [0, 1, 2].map(|c| a[c] + (b[c] - a[c]) * t);
    let pixels = (0..n * n)
        .map(|k| {
            let x = ((k % n) as f32 + 0.5) * dx;
            let z = ((k / n) as f32 + 0.5) * dz;
            let ground = height_m(x, z);
            let depth = water_m(x, z) - ground;
            let rgb = if depth > 0.0 {
                mix(SHALLOWS, DEEPS, (depth / DEEP_WATER_M).min(1.0).sqrt())
            } else {
                let slope = |a: f32, b: f32, d: f32| RELIEF_EXAGGERATION * (a - b) / (2.0 * d);
                let normal = cw_core::glam::Vec3::new(
                    slope(height_m(x - dx, z), height_m(x + dx, z), dx),
                    1.0,
                    slope(height_m(x, z - dz), height_m(x, z + dz), dz),
                )
                .normalize();
                // Flat ground keeps its tint.
                let shade = (0.45 + 0.55 * normal.dot(light).max(0.0) / light.y).min(1.25);
                land_tint(ground - sea_level_m).map(|c| c * shade)
            };
            let [r, g, b] = rgb.map(|c| c.round().clamp(0.0, 255.0) as u8);
            Color32::from_rgb(r, g, b)
        })
        .collect();
    ColorImage::new([n, n], pixels)
}

/// The tint of land `above_m` metres above the sea.
fn land_tint(above_m: f32) -> [f32; 3] {
    let k = LAND.partition_point(|(h, _)| *h <= above_m);
    if k == 0 {
        return LAND[0].1;
    }
    let (from, a) = LAND[k - 1];
    let Some(&(to, b)) = LAND.get(k) else {
        return a;
    };
    let t = (above_m - from) / (to - from);
    [0, 1, 2].map(|c| a[c] + (b[c] - a[c]) * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 1000 m island: a cone in the north-east quarter, the sea at 80 m around it.
    fn island() -> ColorImage {
        let cone = |x: f32, z: f32| 180.0 - 0.6 * (x - 750.0).hypot(z - 250.0);
        relief_map((1000.0, 1000.0), 80.0, cone, |_, _| 80.0)
    }

    #[test]
    fn a_world_without_a_map_gets_a_relief_that_is_north_up() {
        let map = island();
        assert_eq!(map.size, [RELIEF_PIXELS; 2]);
        let at = |x: f32, z: f32| {
            let (u, v) = cw_ui::map_uv((x, z), (1000.0, 1000.0));
            let px = |t: f32| (t * RELIEF_PIXELS as f32) as usize;
            map.pixels[px(v) * RELIEF_PIXELS + px(u)]
        };
        let is_water = |c: Color32| c.b() > c.r();
        assert!(
            !is_water(at(750.0, 250.0)),
            "the island is in the north-east"
        );
        for (x, z) in [(250.0, 250.0), (250.0, 750.0), (750.0, 750.0)] {
            assert!(is_water(at(x, z)), "{x} {z}");
        }
        // Lit from the north-west, darker in the south-east; deeper water is darker.
        let luma = |c: Color32| u32::from(c.r()) + u32::from(c.g()) + u32::from(c.b());
        assert!(luma(at(700.0, 200.0)) > luma(at(800.0, 300.0)) + 60);
        assert!(luma(at(570.0, 250.0)) > luma(at(100.0, 900.0)));
        assert_eq!(map, island(), "the same every time");
    }

    #[test]
    fn dry_places_have_no_water() {
        let map = relief_map((500.0, 500.0), 80.0, |_, _| 90.0, |_, _| f32::NAN);
        assert!(map.pixels.iter().all(|c| c.g() > c.b()));
    }

    #[test]
    fn halving_keeps_the_mean() {
        let px = |v: u8| Color32::from_rgb(v, 0, 255);
        let image = ColorImage::new([2, 2], vec![px(0), px(40), px(80), px(120)]);
        let half = halved(&image);
        assert_eq!((half.size, half.pixels.as_slice()), ([1, 1], &[px(60)][..]));
    }

    #[test]
    fn the_map_of_the_tuscany_pack_lies_on_its_terrain() {
        let pack =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/tuscany_2100");
        let map = MapImage::load_file(&pack.join(cw_data::MAP_FILE)).expect("map");
        let dem = DemRaster::load_file(&pack.join(cw_data::TERRAIN_DEM_FILE)).expect("terrain");
        let elevation = dem.elevations_m();
        // The sea of the map (OpenStreetMap's water blue) against the sea of the terrain, with the
        // terrain as it is and mirrored in either axis.
        let is_sea = |u: f32, v: f32| {
            let px = |t: f32, n: usize| ((t * n as f32) as usize).min(n - 1);
            let k = 3 * (px(v, map.pixels.1) * map.pixels.0 + px(u, map.pixels.0));
            let near = |c: usize, want: i32| (i32::from(map.rgb[k + c]) - want).abs() < 12;
            near(0, 170) && near(1, 211) && near(2, 223)
        };
        let agreement = |place: fn(f32, f32) -> (f32, f32)| {
            let (w, h) = dem.pixels;
            let same = (0..w * h).filter(|k| {
                let (x, z) = ((k % w) as f32 + 0.5, (k / w) as f32 + 0.5);
                let (u, v) = cw_ui::map_uv((x, z), (w as f32, h as f32));
                let (u, v) = place(u, v);
                is_sea(u, v) == (elevation[*k] < 0.0)
            });
            same.count() as f32 / (w * h) as f32
        };
        let straight = agreement(|u, v| (u, v));
        assert!(straight > 0.96, "{straight}");
        assert!(agreement(|u, v| (u, 1.0 - v)) < 0.92);
        assert!(agreement(|u, v| (1.0 - u, v)) < 0.92);
    }
}
