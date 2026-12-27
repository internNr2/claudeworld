//! Smoke and steam of machines (R10 Stage 1): each plume a leaning, widening cone of drifting
//! puffs marched in the fragment shader (`vs_plume`, `fs_plume` of `smooth_smoke.wgsl`) in the
//! box around it, lit like the smoke of the atmosphere window and stopped at the opaque depth.
//! Without plumes nothing is uploaded or drawn.
//!
//! Under a roof a plume rises straight (the wind is outside) and thins out below the ceiling; in
//! the open it ends where the wind drives it into something. The voxels along its axis are read
//! once a frame, for the plumes that are drawn only: at most two times 50 each.

use crate::mesher::MaterialTable;
use crate::roof::clearance_m;
use bytemuck::{Pod, Zeroable};
use cw_core::glam::{DVec3, Vec2, Vec3};
use cw_voxel::VoxelRead;

/// Most plumes drawn at once (the nearest).
pub const MAX_PLUMES: usize = 16;
/// Vertices of the box around a plume.
const BOX_VERTICES: u32 = 36;
/// Speed the gas rises at, m/s (a warm plume of a few kilowatts).
const RISE_M_S: f32 = 1.1;
/// A plume leans over at most this far, as a share of its height.
const MAX_LEAN: f32 = 0.8;

/// One plume to draw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plume {
    /// Where it leaves the chimney, world metres.
    pub base_m: DVec3,
    /// Radius there, m.
    pub radius_m: f32,
    /// Height at which it is gone, m.
    pub height_m: f32,
    /// Extinction in its middle at the base, 1/m.
    pub density_per_m: f32,
    /// Share of light it scatters: near 1 for steam, small for soot.
    pub albedo: f32,
}

impl Plume {
    fn is_drawn(&self) -> bool {
        let sizes = [self.radius_m, self.height_m, self.density_per_m];
        sizes.iter().all(|v| v.is_finite() && *v > 1.0e-3) && self.base_m.is_finite()
    }
}

/// `struct Plume` of `smooth_smoke.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
struct PlumeGpu {
    /// Camera-relative foot (m), radius there (m).
    base: [f32; 4],
    /// Lean at the top (x, z) (m), height (m), extinction (1/m).
    shape: [f32; 4],
    /// Albedo, rise speed (m/s), seed, height of the ceiling over the foot (m; the height of the
    /// plume or more: none).
    look: [f32; 4],
}

impl PlumeGpu {
    /// Fits the plume under what is over it. `clearance` gives the free height above the foot of
    /// the plume along a path (the drift at a height), none if nothing is in the way.
    fn meet_ceiling(&mut self, clearance: impl Fn(&dyn Fn(f32) -> Vec2) -> Option<f32>) {
        if let Some(free_m) = clearance(&|_| Vec2::ZERO) {
            [self.shape[0], self.shape[1]] = [0.0; 2];
            self.look[3] = free_m;
            return;
        }
        let [x, z, height_m, _] = self.shape;
        // The axis of `pl_density`.
        let axis = |h: f32| Vec2::new(x, z) * (h / height_m).clamp(0.0, 1.0).powf(1.5);
        if let Some(free_m) = clearance(&axis) {
            self.look[3] = free_m;
        }
    }
}

/// The nearest plumes in view, farthest first so that they blend in order.
fn plan(
    plumes: &[Plume],
    cam: DVec3,
    wind_m_s: [f32; 2],
    visible: impl Fn(Vec3, Vec3) -> bool,
    clearance: impl Fn(&Plume, &dyn Fn(f32) -> Vec2) -> Option<f32>,
) -> Vec<PlumeGpu> {
    let mut near: Vec<(f64, &Plume, PlumeGpu)> = plumes
        .iter()
        .filter(|p| p.is_drawn())
        .filter_map(|p| {
            let rel = (p.base_m - cam).as_vec3();
            let lean = (Vec2::from_array(wind_m_s) / RISE_M_S * 0.25).clamp_length_max(MAX_LEAN);
            let lean = lean * p.height_m;
            let wide =
                Vec3::new(1.0, 0.0, 1.0) * (p.radius_m + 0.3 * p.height_m + 0.3 * p.radius_m);
            let top = rel + Vec3::new(lean.x, p.height_m, lean.y);
            visible(rel.min(top) - wide, rel.max(top) + wide).then(|| {
                // The seed depends on the place, so that no two plumes puff in step.
                let seed = (p.base_m.x * 1.7 + p.base_m.z * 2.3).rem_euclid(64.0) as f32;
                let gpu = PlumeGpu {
                    base: rel.extend(p.radius_m).to_array(),
                    shape: [lean.x, lean.y, p.height_m, p.density_per_m],
                    look: [p.albedo.clamp(0.0, 1.0), RISE_M_S, seed, p.height_m],
                };
                (p.base_m.distance_squared(cam), p, gpu)
            })
        })
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    near.truncate(MAX_PLUMES);
    (near.into_iter().rev())
        .map(|(_, p, mut gpu)| {
            gpu.meet_ceiling(|path| clearance(p, path));
            gpu
        })
        .filter(|gpu| gpu.look[3] > 0.0)
        .collect()
}

/// Pipeline, uniform and list of the plumes.
pub(crate) struct PlumeGpuState {
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    bind: wgpu::BindGroup,
    plumes: Vec<Plume>,
    drawn: u32,
}

impl PlumeGpuState {
    /// The plume pipeline in the smoke shader `module`, drawing into `target`.
    pub(crate) fn new(
        device: &wgpu::Device,
        module: &wgpu::ShaderModule,
        target: wgpu::ColorTargetState,
        frame_bgl: &wgpu::BindGroupLayout,
        depth_bgl: &wgpu::BindGroupLayout,
    ) -> Self {
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("smooth plumes bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("smooth plumes"),
            bind_group_layouts: &[Some(frame_bgl), Some(depth_bgl), Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("smooth plumes"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some("vs_plume"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            // The far sides of the box, so that a plume around the camera is drawn, too.
            primitive: wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Front),
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some("fs_plume"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(target)],
            }),
            multiview_mask: None,
            cache: None,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("smooth plumes"),
            size: (size_of::<PlumeGpu>() * MAX_PLUMES) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("smooth plumes"),
            layout: &bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 3,
                resource: uniform.as_entire_binding(),
            }],
        });
        Self {
            pipeline,
            uniform,
            bind,
            plumes: Vec::new(),
            drawn: 0,
        }
    }

    pub(crate) fn set(&mut self, plumes: &[Plume]) {
        self.plumes.clear();
        self.plumes.extend_from_slice(plumes);
    }

    /// Uploads the plumes in view, kept under the roofs of `world`; returns whether there are any.
    #[allow(clippy::too_many_arguments)] // one frame's inputs
    pub(crate) fn prepare<W: VoxelRead + ?Sized>(
        &mut self,
        queue: &wgpu::Queue,
        world: &W,
        table: &MaterialTable,
        cam: DVec3,
        wind_m_s: [f32; 2],
        enabled: bool,
        visible: impl Fn(Vec3, Vec3) -> bool,
    ) -> bool {
        self.drawn = 0;
        if !enabled || self.plumes.is_empty() {
            return false;
        }
        let gpu = plan(&self.plumes, cam, wind_m_s, visible, |p, path| {
            clearance_m(world, table, p.base_m, p.height_m, path)
        });
        if !gpu.is_empty() {
            queue.write_buffer(&self.uniform, 0, bytemuck::cast_slice(&gpu));
        }
        self.drawn = gpu.len() as u32;
        self.drawn > 0
    }

    pub(crate) fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame: &wgpu::BindGroup,
        depth: &wgpu::BindGroup,
    ) {
        if self.drawn == 0 {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, frame, &[]);
        pass.set_bind_group(1, depth, &[]);
        pass.set_bind_group(2, &self.bind, &[]);
        pass.draw(0..BOX_VERTICES, 0..self.drawn);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(z: f64) -> Plume {
        Plume {
            base_m: DVec3::new(500.0, 20.0, z),
            radius_m: 0.1,
            height_m: 3.0,
            density_per_m: 2.0,
            albedo: 0.4,
        }
    }

    /// Nothing overhead.
    fn open(_: &Plume, _: &dyn Fn(f32) -> Vec2) -> Option<f32> {
        None
    }

    #[test]
    fn smoke_stays_under_the_roof_over_its_chimney() {
        let reg = cw_data::MaterialRegistry::load_bundled().expect("materials");
        let table = MaterialTable::from_registry_opts(&reg, true);
        let wood = (0..reg.len()).find(|&i| table.is_wood(i)).expect("wood");
        let laid = cw_voxel::Voxel::placed(cw_core::ids::MaterialId(wood as u16));
        let p = cw_core::coords::VoxelPos::new;
        let bounds = cw_voxel::VoxelBounds::new(p(0, 0, 0), p(320, 320, 320));
        let mut world = cw_voxel::VoxelWorld::new(bounds);
        // A roof of 6 x 6 m, its underside at 5 m.
        world.fill_box(p(100, 50, 100), p(160, 51, 160), laid);
        let smoke = |x: f64, y: f64, wind| {
            let plume = Plume {
                base_m: DVec3::new(x, y, 13.0),
                ..at(0.0)
            };
            let clear = |q: &Plume, path: &dyn Fn(f32) -> Vec2| {
                clearance_m(&world, &table, q.base_m, q.height_m, path)
            };
            plan(&[plume], DVec3::ZERO, wind, |_, _| true, clear)
        };
        let gale = [8.0, 0.0];
        // Inside: straight up in any wind, and gone at the ceiling.
        let inside = smoke(13.0, 3.5, gale)[0];
        assert!((inside.look[3] - 1.5).abs() < 1.0e-3, "{inside:?}");
        assert_eq!(inside.shape[..2], [0.0, 0.0]);
        // Too low to reach it, over it, beside it: the whole plume, leaning.
        for (x, y) in [(13.0, 1.5), (13.0, 5.2), (17.0, 3.5)] {
            let free = smoke(x, y, gale)[0];
            assert_eq!(free.look[3], 3.0, "{x} {y}");
            assert!(free.shape[0] > 1.0);
        }
        // Beside it in the wind that blows it in under the eaves: it ends there.
        let blown = smoke(9.8, 3.5, gale)[0];
        assert!((blown.look[3] - 1.5).abs() < 1.0e-3 && blown.shape[0] > 1.0);
        // An outlet inside the roof smokes nowhere.
        assert!(smoke(13.0, 5.05, [0.0; 2]).is_empty());
    }

    #[test]
    fn the_nearest_plumes_in_view_are_drawn_far_ones_first() {
        let cam = DVec3::new(500.0, 20.0, 0.0);
        let mut plumes: Vec<Plume> = (0..MAX_PLUMES + 4).map(|i| at(i as f64)).collect();
        plumes.push(Plume {
            density_per_m: 0.0,
            ..at(1.5)
        });
        plumes.push(Plume {
            height_m: f32::NAN,
            ..at(1.5)
        });
        let gpu = plan(&plumes, cam, [0.0; 2], |_, _| true, open);
        assert_eq!(gpu.len(), MAX_PLUMES);
        assert_eq!(gpu[0].base[2], MAX_PLUMES as f32 - 1.0);
        assert_eq!(gpu[MAX_PLUMES - 1].base, [0.0, 0.0, 0.0, 0.1]);
        assert!(plan(&plumes, cam, [0.0; 2], |_, _| false, open).is_empty());
    }

    #[test]
    fn the_wind_leans_a_plume_over_but_never_lays_it_down() {
        let lean = |wind| plan(&[at(0.0)], DVec3::ZERO, wind, |_, _| true, open)[0].shape;
        assert_eq!(lean([0.0, 0.0])[..2], [0.0, 0.0]);
        let breeze = lean([1.0, 0.0]);
        assert!(breeze[0] > 0.5 && breeze[1] == 0.0);
        let storm = lean([-40.0, 0.0]);
        assert!((storm[0] + MAX_LEAN * 3.0).abs() < 1e-4);
    }
}
