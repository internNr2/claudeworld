//! Hydro surface texture (`smooth_hydro_surface.wgsl`): soil saturation, the light scattering of
//! the suspended sediment and the level of the open water (carried up to two cells over the bank),
//! baked from the hydro simulation's GPU buffers (read only) over a window of [`SURFACE_TEXELS`]
//! cells around the camera, four times a second. The terrain darkens wet banks and shades the
//! river bed with it and the water turns turbid with it; without a hydro grid it is not baked and
//! both stay dry and clear.
//!
//! The bake also marks the squares of the window that hold open water ([`WaterTiles`], read back a
//! few frames later), so that only the terrain there draws with the waterline shading.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use cw_core::glam::DVec3;
use cw_render::WaterGrid;

pub(crate) const HYDRO_SURFACE_WGSL: &str =
    include_str!("../assets/shaders/smooth_hydro_surface.wgsl");

/// Texels (hydro cells) per side of the window (about 205 m of 0.4 m cells, the drawn water).
pub(crate) const SURFACE_TEXELS: u32 = 1024;
/// The texture is rebaked this often (s of animation time) ...
const BAKE_PERIOD_S: f32 = 0.25;
/// ... or when the camera has moved this many cells from the window centre.
const RECENTRE_CELLS: i64 = 48;

/// Cells per side of a water tile (`TILE_CELLS` in the shader) and tiles per side of the window.
const TILE_CELLS: u32 = 32;
const TILES: u32 = SURFACE_TEXELS / TILE_CELLS;
const TILE_BYTES: u64 = (TILES * TILES) as u64 * 4;

/// States of the readback of the water tiles.
const IDLE: u8 = 0;
const MAPPING: u8 = 1;
const READY: u8 = 2;

/// Which squares of the ground hold open water, or have it within two cells.
#[derive(Clone, Debug)]
pub(crate) struct WaterTiles {
    /// World (x, z) of the corner of the first tile, m.
    origin_m: [f64; 2],
    /// Edge of a tile, m.
    tile_m: f64,
    /// Row by row (z), [`TILES`] squared: not 0 where there is water.
    wet: Vec<u32>,
}

impl WaterTiles {
    /// Whether the square of edge `side_m` at world (x, z) `min_m` reaches a tile with water.
    pub(crate) fn touches(&self, min_m: [f64; 2], side_m: f64) -> bool {
        let range = |axis: usize| {
            let lo = (min_m[axis] - self.origin_m[axis]) / self.tile_m;
            let hi = lo + side_m / self.tile_m;
            // A negative float casts to 0; `hi` is exclusive.
            lo.floor() as usize..(hi.ceil() as usize).min(TILES as usize)
        };
        range(1).any(|j| range(0).any(|i| self.wet[j * TILES as usize + i] != 0))
    }

    /// Whether there is any water at all.
    pub(crate) fn any(&self) -> bool {
        self.wet.iter().any(|&w| w != 0)
    }
}

/// Mirrors `Params` in `smooth_hydro_surface.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    grid: [u32; 4],
    window: [u32; 4],
    scatter: [[f32; 4]; 2],
    /// x: height (um) the stored water levels count from.
    reference: [i32; 4],
}

/// Where the scene shaders find the texture (see `EnvUniform` in renderer.rs).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SurfaceParams {
    /// World (x, z) of the centre of texel (0, 0), 1 / extent (1/m), 1 when valid.
    pub hydro: [f32; 4],
    /// Texel (cell) size in metres.
    pub texel_m: f32,
    /// World height (m) the water levels in the texture count from.
    pub reference_m: f32,
}

/// The height the water levels count from for a camera at height `cam_y_m`: whole metres next to
/// the camera, so the half floats of the texture resolve a level near it to millimetres at any
/// altitude (and to 3 cm at 64 m). Returns metres and micrometres (the unit of the grid).
fn level_reference(cam_y_m: f64) -> (f32, i32) {
    // The grid's own heights are i32 micrometres.
    let m = if cam_y_m.is_finite() {
        cam_y_m.round().clamp(-2000.0, 2000.0)
    } else {
        0.0
    };
    (m as f32, m as i32 * 1_000_000)
}

struct Bound {
    /// Identity of the buffers the bind group holds.
    key: (wgpu::Buffer, wgpu::Buffer, Option<wgpu::Buffer>),
    bind: wgpu::BindGroup,
}

/// The hydro surface bake.
pub(crate) struct HydroSurface {
    pipeline: wgpu::ComputePipeline,
    bgl: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    /// Stands in for the sediment buffer when erosion is off.
    dummy: wgpu::Buffer,
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    bound: Option<Bound>,
    /// Bake in the next encoded frame.
    bake: bool,
    last_bake: Option<(f32, i64, i64)>,
    surface: SurfaceParams,
    /// Water marks of the last bake, and their copy for the CPU.
    marks: wgpu::Buffer,
    readback: wgpu::Buffer,
    readback_state: Arc<AtomicU8>,
    /// This frame's bake is copied to `readback`.
    copy: bool,
    /// Origin and tile size of the marks in `readback` (none: they are of no use any more).
    copied: Option<([f64; 2], f64)>,
    tiles: Option<WaterTiles>,
}

impl HydroSurface {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("smooth hydro surface"),
            source: wgpu::ShaderSource::Wgsl(HYDRO_SURFACE_WGSL.into()),
        });
        let storage = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("smooth hydro surface"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                storage(1),
                storage(2),
                storage(3),
                storage(4),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::Rgba16Float,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("smooth hydro surface"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("smooth hydro surface"),
            layout: Some(&layout),
            module: &module,
            entry_point: Some("cs_hydro_surface"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("smooth hydro surface"),
            size: wgpu::Extent3d {
                width: SURFACE_TEXELS,
                height: SURFACE_TEXELS,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let buffer = |label: &str, size: u64, usage: wgpu::BufferUsages| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        Self {
            pipeline,
            bgl,
            params: buffer(
                "smooth hydro surface params",
                size_of::<Params>() as u64,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            dummy: buffer(
                "smooth hydro surface dummy sediment",
                256,
                wgpu::BufferUsages::STORAGE,
            ),
            _texture: texture,
            view,
            bound: None,
            bake: false,
            last_bake: None,
            surface: SurfaceParams::default(),
            marks: buffer(
                "smooth water tiles",
                TILE_BYTES,
                wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
            ),
            readback: buffer(
                "smooth water tiles readback",
                TILE_BYTES,
                wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            ),
            readback_state: Arc::new(AtomicU8::new(IDLE)),
            copy: false,
            copied: None,
            tiles: None,
        }
    }

    /// Where the open water is (none without a grid and until the first bake has come back).
    pub(crate) fn water_tiles(&self) -> Option<&WaterTiles> {
        self.tiles.as_ref()
    }

    /// Call after the frame's command buffer was submitted: fetches the water marks of its bake
    /// and takes those that have arrived.
    pub(crate) fn after_submit(&mut self, device: &wgpu::Device) {
        if std::mem::take(&mut self.copy) {
            self.readback_state.store(MAPPING, Ordering::Release);
            let state = self.readback_state.clone();
            self.readback
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    let next = if result.is_ok() { READY } else { IDLE };
                    state.store(next, Ordering::Release);
                });
        }
        if self.readback_state.load(Ordering::Acquire) == IDLE {
            return;
        }
        let _ = device.poll(wgpu::PollType::Poll);
        if self.readback_state.load(Ordering::Acquire) != READY {
            return;
        }
        if let Some((origin_m, tile_m)) = self.copied.take() {
            let data = self.readback.slice(..).get_mapped_range();
            self.tiles = Some(WaterTiles {
                origin_m,
                tile_m,
                wet: bytemuck::cast_slice(&data).to_vec(),
            });
        }
        self.readback.unmap();
        self.readback_state.store(IDLE, Ordering::Release);
    }

    /// The texture (r saturation, g sediment scattering 1/m, b water level times a, a = how much
    /// the water of this cell or a neighbour counts).
    pub(crate) fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// Where the scene shaders find the texture this frame (invalid without a grid).
    pub(crate) fn params(&self) -> SurfaceParams {
        self.surface
    }

    /// Follows the grid and the camera; decides whether to rebake this frame.
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        grid: Option<&WaterGrid>,
        cam: DVec3,
        time_s: f32,
    ) {
        self.bake = false;
        self.copy = false;
        let Some((g, soil)) = grid.and_then(|g| g.soil.as_ref().map(|s| (g, s))) else {
            self.bound = None;
            self.last_bake = None;
            self.surface = SurfaceParams::default();
            self.tiles = None;
            self.copied = None;
            return;
        };
        let sediment = g.sediment.as_ref();
        let key = (
            soil.water.clone(),
            soil.params.clone(),
            sediment.map(|s| s.buffer.clone()),
        );
        if self.bound.as_ref().is_none_or(|b| b.key != key) {
            let sed = sediment.map_or(&self.dummy, |s| &s.buffer);
            let entries = [
                (0, self.params.as_entire_binding()),
                (1, g.ground_depth.as_entire_binding()),
                (2, soil.water.as_entire_binding()),
                (3, soil.params.as_entire_binding()),
                (4, sed.as_entire_binding()),
                (5, wgpu::BindingResource::TextureView(&self.view)),
                (6, self.marks.as_entire_binding()),
            ];
            let entries: Vec<_> = entries
                .into_iter()
                .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource })
                .collect();
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("smooth hydro surface"),
                layout: &self.bgl,
                entries: &entries,
            });
            self.bound = Some(Bound { key, bind });
            self.last_bake = None;
        }
        // Window of texels around the camera, inside the grid.
        let cs = g.cell_size_m;
        let side = i64::from(SURFACE_TEXELS.min(g.cells));
        let local = |c: f64, origin_cell: i32| (c / cs).floor() as i64 - i64::from(origin_cell);
        let first = |c: f64, origin_cell: i32| {
            (local(c, origin_cell) - side / 2).clamp(0, (i64::from(g.cells) - side).max(0))
        };
        let (i0, j0) = (first(cam.x, g.origin_cell.0), first(cam.z, g.origin_cell.1));
        let abs = (
            i0 + i64::from(g.origin_cell.0),
            j0 + i64::from(g.origin_cell.1),
        );
        let due = match self.last_bake {
            None => true,
            Some((t0, ai, aj)) => {
                time_s - t0 >= BAKE_PERIOD_S
                    || time_s < t0
                    || (ai - abs.0).abs() > RECENTRE_CELLS
                    || (aj - abs.1).abs() > RECENTRE_CELLS
            }
        };
        if !due {
            return;
        }
        let mut scatter = [[0.0f32; 4]; 2];
        if let Some(s) = sediment {
            for (c, k) in s.scatter_m_per_bu.iter().enumerate() {
                scatter[c / 4][c % 4] = *k;
            }
        }
        let (reference_m, reference_um) = level_reference(cam.y);
        let params = Params {
            grid: [
                g.cells,
                g.origin_slot.0,
                g.origin_slot.1,
                sediment.map_or(0, |s| s.channels.min(8)),
            ],
            window: [
                i0 as u32,
                j0 as u32,
                SURFACE_TEXELS,
                u32::from(sediment.is_some()),
            ],
            scatter,
            reference: [reference_um, 0, 0, 0],
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
        self.bake = true;
        if self.readback_state.load(Ordering::Acquire) == IDLE {
            self.copy = true;
            self.copied = Some((
                [abs.0 as f64 * cs, abs.1 as f64 * cs],
                f64::from(TILE_CELLS) * cs,
            ));
        }
        self.last_bake = Some((time_s, abs.0, abs.1));
        self.surface = SurfaceParams {
            hydro: [
                ((abs.0 as f64 + 0.5) * cs) as f32,
                ((abs.1 as f64 + 0.5) * cs) as f32,
                (1.0 / (f64::from(SURFACE_TEXELS) * cs)) as f32,
                1.0,
            ],
            texel_m: cs as f32,
            reference_m,
        };
    }

    /// Whether this frame bakes (and so writes its timestamps).
    pub(crate) fn baking(&self) -> bool {
        self.bake && self.bound.is_some()
    }

    /// Records the bake when it is due (a compute pass of its own).
    pub(crate) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        timestamps: Option<wgpu::ComputePassTimestampWrites<'_>>,
    ) {
        let Some(b) = self.bound.as_ref().filter(|_| self.bake) else {
            return;
        };
        encoder.clear_buffer(&self.marks, 0, None);
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("smooth hydro surface"),
            timestamp_writes: timestamps,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &b.bind, &[]);
        pass.dispatch_workgroups(SURFACE_TEXELS / 8, SURFACE_TEXELS / 8, 1);
        drop(pass);
        if self.copy {
            encoder.copy_buffer_to_buffer(&self.marks, 0, &self.readback, 0, TILE_BYTES);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hydro_surface_shader_validates() {
        let module = naga::front::wgsl::parse_str(HYDRO_SURFACE_WGSL).expect("parse");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("validate");
    }

    #[test]
    fn params_match_the_shader_layout() {
        assert_eq!(size_of::<Params>(), 80);
        assert!(HYDRO_SURFACE_WGSL.contains(&format!("const TILE_CELLS: u32 = {TILE_CELLS}u;")));
    }

    #[test]
    fn water_tiles_find_the_ground_at_the_water() {
        let mut wet = vec![0; (TILES * TILES) as usize];
        // Tile (3, 2): x 38.4..51.2 m and z 25.6..38.4 m from the origin.
        wet[(2 * TILES + 3) as usize] = 1;
        let t = WaterTiles {
            origin_m: [-100.0, 50.0],
            tile_m: 12.8,
            wet,
        };
        assert!(t.any());
        let at = |x: f64, z: f64| t.touches([x - 100.0, z + 50.0], 12.8);
        assert!(at(38.4, 25.6) && at(30.0, 20.0) && at(50.0, 38.0));
        assert!(!at(25.5, 25.6) && !at(51.3, 25.6) && !at(38.4, 12.7) && !at(38.4, 38.5));
        // Outside the window nothing is known, on any side.
        for (x, z) in [(-500.0, 30.0), (900.0, 30.0), (40.0, -500.0), (40.0, 900.0)] {
            assert!(!at(x, z), "{x} {z}");
        }
        let dry = WaterTiles {
            wet: vec![0; (TILES * TILES) as usize],
            ..t
        };
        assert!(!dry.any() && !dry.touches([-100.0, 50.0], 500.0));
    }

    #[test]
    fn the_level_reference_stays_near_the_camera_and_in_range() {
        for y in [-12.4, 0.0, 0.49, 87.6, 1234.5] {
            let (m, um) = level_reference(y);
            assert!((f64::from(m) - y).abs() <= 0.5, "{y}: {m}");
            assert_eq!(f64::from(um) * 1.0e-6, f64::from(m));
            assert_eq!(level_reference(y), (m, um));
        }
        for y in [f64::NAN, f64::INFINITY, 1.0e9, -1.0e9] {
            let (m, um) = level_reference(y);
            assert!(m.is_finite() && f64::from(um) * 1.0e-6 == f64::from(m));
        }
    }
}
