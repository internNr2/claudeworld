//! Stage 1: base relief. Domain-warped fractal hills, ridged mountain ranges and a continental
//! mask that drops the finite world's edge into the sea. A data pack with a real elevation model
//! replaces all of it ([`from_dem`]).

use crate::config::WorldConfig;
use crate::data::ReliefData;
use crate::grid::Grid;
use crate::noise::{Fractal, simplex, smoothstep, stream};
use cw_data::DemRaster;
use rayon::prelude::*;

/// Generates the initial terrain height (metres, absolute) for every plan cell.
pub fn generate(cfg: &WorldConfig, r: &ReliefData) -> Grid<f32> {
    let (w, h) = cfg.cells();
    let seed = cfg.seed;
    let warp_x = simplex(
        seed,
        stream::WARP_X,
        r.warp_frequency_per_m,
        Fractal::Fbm,
        2,
    );
    let warp_z = simplex(
        seed,
        stream::WARP_Z,
        r.warp_frequency_per_m,
        Fractal::Fbm,
        2,
    );
    let coast = simplex(
        seed,
        stream::COAST,
        r.coast_noise_frequency_per_m,
        Fractal::Fbm,
        4,
    );
    let hills = simplex(
        seed,
        stream::HILLS,
        r.hills_frequency_per_m,
        Fractal::Fbm,
        r.hills_octaves,
    );
    let mask = simplex(
        seed,
        stream::MOUNTAIN_MASK,
        r.mountain_mask_frequency_per_m,
        Fractal::Fbm,
        3,
    );
    let ridges = simplex(
        seed,
        stream::RIDGES,
        r.ridge_frequency_per_m,
        Fractal::Ridged,
        r.ridge_octaves,
    );

    let (sx, sz) = cfg.size_m;
    let cell = cfg.plan_cell_m;
    let mut data = vec![0.0f32; w * h];
    data.par_chunks_mut(w).enumerate().for_each(|(j, row)| {
        let z = (j as f32 + 0.5) * cell;
        for (i, out) in row.iter_mut().enumerate() {
            let x = (i as f32 + 0.5) * cell;
            let xw = x + r.warp_amplitude_m * warp_x.get_noise_2d(x, z);
            let zw = z + r.warp_amplitude_m * warp_z.get_noise_2d(x + 5000.0, z - 3000.0);

            // Superellipse distance to the edge: 1 in the middle, 0 at the border.
            let nx = (2.0 * x / sx - 1.0).abs();
            let nz = (2.0 * z / sz - 1.0).abs();
            let edge = 1.0 - (nx.powi(3) + nz.powi(3)).powf(1.0 / 3.0);
            let coastal = edge + r.coast_noise_amplitude * coast.get_noise_2d(x, z) - r.coast_inset;
            let land = smoothstep(-r.coast_width, r.coast_width, coastal);

            let base = -r.sea_floor_depth_m + (r.sea_floor_depth_m + r.lowland_height_m) * land;
            let hill = r.hills_amplitude_m * land * hills.get_noise_2d(xw, zw);
            let range = smoothstep(
                r.mountain_mask_threshold - r.mountain_mask_width,
                r.mountain_mask_threshold + r.mountain_mask_width,
                mask.get_noise_2d(xw, zw),
            ) * smoothstep(0.55, 1.0, land);
            let ridge = (ridges.get_noise_2d(xw, zw) * 0.5 + 0.5).clamp(0.0, 1.0);
            let elev = base + hill + range * r.mountain_height_m * ridge.powf(1.4);
            *out = cfg.sea_level_m + elev.max(-r.sea_floor_depth_m);
        }
    });
    Grid::from_vec(w, h, data)
}

/// Lowest frequency of the relief added to an elevation model, 1/m: about the 30 m between the
/// posts of the global models. The octaves above it reach down to the plan cells.
const DEM_DETAIL_FREQUENCY_PER_M: f32 = 1.0 / 32.0;
/// Height above the sea at which the added relief has its full amplitude, m. It fades out towards
/// the shore, so the real coastline stays where it is.
const DEM_DETAIL_FULL_M: f32 = 6.0;

/// The terrain height (metres, absolute) of every plan cell from a real elevation model: bicubic
/// between its pixels, shifted so that real 0 m is the sea level of the world. Ground beyond the
/// edge of the model continues its border.
pub fn from_dem(cfg: &WorldConfig, dem: &DemRaster) -> Grid<f32> {
    let (w, h) = cfg.cells();
    let model = Grid::from_vec(dem.pixels.0, dem.pixels.1, dem.elevations_m());
    let pixels_per_m = (
        model.w as f32 / dem.spec.size_m.0,
        model.h as f32 / dem.spec.size_m.1,
    );
    let detail = simplex(
        cfg.seed,
        stream::DEM_DETAIL,
        DEM_DETAIL_FREQUENCY_PER_M,
        Fractal::Fbm,
        3,
    );
    let cell = cfg.plan_cell_m;
    let elevation =
        |x: f32, z: f32| model.bicubic(x * pixels_per_m.0 - 0.5, z * pixels_per_m.1 - 0.5);
    let mut data = vec![0.0f32; w * h];
    data.par_chunks_mut(w).enumerate().for_each(|(j, row)| {
        let z = (j as f32 + 0.5) * cell;
        for (i, out) in row.iter_mut().enumerate() {
            let x = (i as f32 + 0.5) * cell;
            let real = elevation(x, z);
            let mut amplitude =
                dem.spec.detail_amplitude_m * smoothstep(0.0, DEM_DETAIL_FULL_M, real);
            if amplitude > 0.0 {
                // Rough on the slopes, calm on the flats.
                let dx = elevation(x + cell, z) - elevation(x - cell, z);
                let dz = elevation(x, z + cell) - elevation(x, z - cell);
                let slope = dx.hypot(dz) / (2.0 * cell);
                amplitude *= 0.3 + 0.7 * smoothstep(0.05, 0.6, slope);
            }
            let added = amplitude.min(0.5 * real.max(0.0)) * detail.get_noise_2d(x, z);
            *out = cfg.sea_level_m + real + added;
        }
    });
    Grid::from_vec(w, h, data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::WorldgenData;
    use cw_data::MaterialRegistry;

    /// A 16 x 16 pixel model of 320 m: a ramp from -20 m in the west to 130 m in the east.
    fn ramp(detail_amplitude_m: f32) -> DemRaster {
        DemRaster {
            spec: cw_data::TerrainDem {
                image: "ramp.png".into(),
                size_m: (320.0, 320.0),
                min_m: -20.0,
                max_m: 130.0,
                sea_level_m: 80.0,
                erosion_passes: 0,
                detail_amplitude_m,
            },
            pixels: (16, 16),
            samples: (0..256).map(|i| (i % 16) * 4369).collect(),
        }
    }

    fn ramp_config() -> WorldConfig {
        WorldConfig {
            size_m: (320.0, 320.0),
            sea_level_m: 90.0,
            ..WorldConfig::default()
        }
    }

    #[test]
    fn an_elevation_model_keeps_its_heights_above_the_sea() {
        let cfg = ramp_config();
        let g = from_dem(&cfg, &ramp(0.0));
        // 10 m per pixel of 20 m; away from the clamped borders the ramp is exact.
        for j in 0..g.h {
            for i in 10..g.w - 10 {
                let real = -20.0 + 10.0 * ((i as f32 + 0.5) * 4.0 / 20.0 - 0.5);
                let got = g.at(i, j) - cfg.sea_level_m;
                assert!((got - real).abs() < 0.02, "{got} for {real} at {i} {j}");
            }
        }
    }

    #[test]
    fn added_relief_is_bounded_and_leaves_the_coastline_alone() {
        let cfg = ramp_config();
        let (plain, rough) = (from_dem(&cfg, &ramp(0.0)), from_dem(&cfg, &ramp(2.0)));
        let sea = cfg.sea_level_m;
        let mut largest = 0.0f32;
        for (a, b) in plain.data.iter().zip(&rough.data) {
            assert_eq!(*a > sea, *b > sea, "the coast moved");
            assert!(*a > sea || a == b, "the sea bed changed");
            largest = largest.max((a - b).abs());
        }
        assert!((0.3..=2.0).contains(&largest), "{largest} m");
        assert_eq!(rough, from_dem(&cfg, &ramp(2.0)));
    }

    #[test]
    fn edges_are_sea_and_interior_has_land() {
        let reg = MaterialRegistry::load_bundled().expect("materials");
        let data = WorldgenData::load_bundled(&reg).expect("data");
        let cfg = WorldConfig {
            size_m: (1024.0, 1024.0),
            ..WorldConfig::default()
        };
        let g = generate(&cfg, &data.terrain.relief);
        let (w, h) = (g.w, g.h);
        for i in 0..w {
            assert!(g.at(i, 0) < cfg.sea_level_m && g.at(i, h - 1) < cfg.sea_level_m);
        }
        for j in 0..h {
            assert!(g.at(0, j) < cfg.sea_level_m && g.at(w - 1, j) < cfg.sea_level_m);
        }
        let land = g.data.iter().filter(|&&v| v > cfg.sea_level_m).count();
        assert!(land > w * h / 5, "land fraction too small: {land}");
        assert!(g.data.iter().all(|v| v.is_finite()));
    }
}
