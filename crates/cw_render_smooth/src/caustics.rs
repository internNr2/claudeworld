//! Caustic tile (`smooth_caustics.wgsl`): the light a rippled water surface throws on the bed, as
//! a small texture that repeats every few metres, computed once per frame while a hydro grid is
//! bound. The waterline shading of the terrain and the boulders reads it instead of evaluating
//! the ripples per pixel: the bed can fill the view, the tile always has the same 65 536 texels.

pub(crate) const CAUSTICS_WGSL: &str = include_str!("../assets/shaders/smooth_caustics.wgsl");

/// Texels per side of the tile (`TEXELS` in the shader).
const TILE_TEXELS: u32 = 256;

/// The caustic tile bake.
pub(crate) struct CausticTile {
    pipeline: wgpu::ComputePipeline,
    params: wgpu::Buffer,
    bind: wgpu::BindGroup,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

impl CausticTile {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let label = Some("smooth caustic tile");
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label,
            source: wgpu::ShaderSource::Wgsl(CAUSTICS_WGSL.into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label,
            layout: None,
            module: &module,
            entry_point: Some("cs_caustics"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label,
            size: wgpu::Extent3d {
                width: TILE_TEXELS,
                height: TILE_TEXELS,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label,
            size: size_of::<[f32; 4]>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
            ],
        });
        Self {
            pipeline,
            params,
            bind,
            texture,
            view,
        }
    }

    /// The tile: r, g = scaled focus of the light in shallow and deep water, b = still noise.
    pub(crate) fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// GPU memory of the tile in bytes.
    pub(crate) fn bytes(&self) -> u64 {
        u64::from(self.texture.width()) * u64::from(self.texture.height()) * 4
    }

    /// Sets the time (s) of the ripples for the next [`CausticTile::encode`].
    pub(crate) fn prepare(&self, queue: &wgpu::Queue, time_s: f32) {
        queue.write_buffer(
            &self.params,
            0,
            bytemuck::bytes_of(&[time_s, 0.0, 0.0, 0.0]),
        );
    }

    /// Records the bake (a compute pass of its own).
    pub(crate) fn encode(&self, encoder: &mut wgpu::CommandEncoder) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("smooth caustic tile"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind, &[]);
        pass.dispatch_workgroups(TILE_TEXELS / 8, TILE_TEXELS / 8, 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_caustic_shader_validates() {
        let module = naga::front::wgsl::parse_str(CAUSTICS_WGSL).expect("parse");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("validate");
    }

    #[test]
    fn the_bake_and_the_terrain_agree_on_the_tile() {
        let terrain = include_str!("../assets/shaders/smooth_terrain.wgsl");
        let shared: Vec<&str> = CAUSTICS_WGSL
            .lines()
            .filter(|l| l.starts_with("const CAUSTIC_"))
            .collect();
        assert_eq!(shared.len(), 3);
        for line in shared {
            assert!(terrain.contains(line), "smooth_terrain.wgsl lacks: {line}");
        }
        assert!(CAUSTICS_WGSL.contains(&format!("const TEXELS: f32 = {TILE_TEXELS}.0;")));
    }

    /// The tile at `time_s` as RGBA bytes.
    fn bake(gpu: &cw_gpu::HeadlessGpu, tile: &CausticTile, time_s: f32) -> Vec<[u8; 4]> {
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("caustic readback"),
            size: tile.bytes(),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        tile.prepare(&gpu.queue, time_s);
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        tile.encode(&mut encoder);
        encoder.copy_texture_to_buffer(
            tile.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(TILE_TEXELS * 4),
                    rows_per_image: None,
                },
            },
            tile.texture.size(),
        );
        gpu.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.expect("map"));
        gpu.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll");
        bytemuck::cast_slice(&slice.get_mapped_range()).to_vec()
    }

    #[test]
    fn the_tile_repeats_without_seams_keeps_the_light_and_is_deterministic() {
        let Ok(gpu) = cw_gpu::HeadlessGpu::new_blocking(cw_gpu::GpuConfig::default()) else {
            eprintln!("no GPU: skipped");
            return;
        };
        let tile = CausticTile::new(&gpu.device);
        let a = bake(&gpu, &tile, 12.5);
        assert_eq!(a, bake(&gpu, &tile, 12.5), "same time, same light");
        let later = bake(&gpu, &tile, 13.0);
        let n = TILE_TEXELS as usize;
        let mean = |f: &dyn Fn(usize) -> f64, len: usize| (0..len).map(f).sum::<f64>() / len as f64;
        for ch in 0..2 {
            // Refraction moves the light about but neither makes nor loses it (stored / 4).
            let light = mean(&|i| f64::from(a[i][ch]) / 255.0 * 4.0, n * n);
            assert!((0.85..1.15).contains(&light), "mean focus {light}");
            let brightest = a.iter().map(|t| t[ch]).max();
            assert!(brightest > Some(120), "bright threads: {brightest:?}");
            assert!(
                a.iter()
                    .zip(&later)
                    .any(|(x, y)| x[ch].abs_diff(y[ch]) > 30)
            );
        }
        assert!(
            a.iter().zip(&later).all(|(x, y)| x[2] == y[2]),
            "still noise"
        );
        // The step over the edge is like the steps inside, along both axes.
        for ch in 0..3 {
            let values: Vec<u8> = a.iter().map(|t| t[ch]).collect();
            let diff = |i: usize, j: usize| f64::from(values[i].abs_diff(values[j]));
            let seam_x = mean(&|y| diff(y * n, y * n + n - 1), n);
            let seam_z = mean(&|x| diff(x, (n - 1) * n + x), n);
            let inside = mean(&|i| diff(i, i + n), n * (n - 1));
            for seam in [seam_x, seam_z] {
                assert!(
                    seam < 2.0 * inside + 1.0,
                    "channel {ch}: {seam} vs {inside}"
                );
            }
        }
    }
}
