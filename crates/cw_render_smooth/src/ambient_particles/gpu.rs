//! GPU side of the ambient particles: one instanced draw of camera-facing motes and fireflies and
//! tumbling leaf quads over the lit HDR frame, tested against the opaque depth (never written),
//! premultiplied so leaves cover and glows add in the same draw. The draw also writes the
//! particles' motion vectors, so the temporal upscaler keeps small moving specks.

use super::{PARTICLE_COUNT, ParticleInstance};
use crate::ballistic_fx::{Bolt, MAX_BOLTS};
use crate::lightning::{ChannelPiece, MAX_PIECES};
use cw_core::glam::{DVec3, Vec3};

/// Instances the buffer holds: every ambient particle, a flame glow per point light, the tracers
/// and sparks, and the channel of a lightning strike.
const CAPACITY: usize = PARTICLE_COUNT + crate::lights::MAX_POINT_LIGHTS + MAX_BOLTS + MAX_PIECES;
/// `misc.x` of a tracer or spark, after the ambient roles.
const BOLT_ROLE: f32 = 3.0;
/// `misc.x` of a piece of a lightning channel.
const LIGHTNING_ROLE: f32 = 4.0;
/// Linear colour of a lightning channel: violet-white.
const LIGHTNING_COLOR: [f32; 3] = [0.62, 0.60, 1.0];
/// Radiance of the channel at full flash, in units of a tracer's.
const LIGHTNING_RADIANCE: f32 = 2.2;
use bytemuck::{Pod, Zeroable};

const TERRAIN_WGSL: &str = include_str!("../../assets/shaders/smooth_terrain.wgsl");
const PARTICLES_WGSL: &str = include_str!("../../assets/shaders/smooth_ambient_particles.wgsl");

/// WGSL of the pass: terrain lighting (sun, sky, shadow cascades) plus the particle shader.
pub(crate) fn particles_wgsl() -> String {
    format!("{TERRAIN_WGSL}\n{PARTICLES_WGSL}")
}

/// Per-instance data (`PIn` of `smooth_ambient_particles.wgsl`): camera-relative position and
/// half size, linear colour and alpha, leaf normal and in-plane angle, role and the step since
/// the previous frame.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
struct ParticleGpu {
    pos_size: [f32; 4],
    color_alpha: [f32; 4],
    orient: [f32; 4],
    misc: [f32; 4],
}

impl From<&ParticleInstance> for ParticleGpu {
    fn from(p: &ParticleInstance) -> Self {
        Self {
            pos_size: [p.rel_m.x, p.rel_m.y, p.rel_m.z, p.half_size_m],
            color_alpha: [p.color[0], p.color[1], p.color[2], p.alpha],
            orient: [p.normal.x, p.normal.y, p.normal.z, p.angle_rad],
            misc: [f32::from(p.role as u8), p.step_m.x, p.step_m.y, p.step_m.z],
        }
    }
}

impl ParticleGpu {
    /// A tracer or spark seen from `cam`: its axis and half length take the place of the leaf
    /// normal and angle, its radiance that of the opacity.
    fn bolt(b: &Bolt, cam: DVec3) -> Self {
        let rel = (b.centre_m - cam).as_vec3();
        Self {
            pos_size: rel.extend(b.half_width_m).to_array(),
            color_alpha: [b.color[0], b.color[1], b.color[2], b.radiance],
            orient: b.axis.extend(b.half_length_m).to_array(),
            misc: [BOLT_ROLE, b.step_m.x, b.step_m.y, b.step_m.z],
        }
    }

    /// A piece of a lightning channel whose foot lies at `foot` (camera relative), at `light` of
    /// its full brightness.
    fn lightning(p: &ChannelPiece, foot: Vec3, light: f32) -> Self {
        let along = p.to_m - p.from_m;
        let centre = foot + 0.5 * (p.from_m + p.to_m);
        let [r, g, b] = LIGHTNING_COLOR;
        Self {
            pos_size: centre.extend(p.half_width_m).to_array(),
            color_alpha: [r, g, b, LIGHTNING_RADIANCE * p.radiance * light],
            orient: along
                .normalize_or(Vec3::NEG_Y)
                .extend(0.5 * along.length())
                .to_array(),
            misc: [LIGHTNING_ROLE, 0.0, 0.0, 0.0],
        }
    }
}

const INSTANCE_ATTRS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
    0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4
];

/// Pipeline and instance buffer of the ambient particles.
pub(crate) struct ParticlesGpu {
    pipeline: wgpu::RenderPipeline,
    instances: wgpu::Buffer,
    count: u32,
}

impl ParticlesGpu {
    pub(crate) fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        velocity_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        samples: u32,
        frame_bgl: &wgpu::BindGroupLayout,
    ) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("smooth ambient particles"),
            source: wgpu::ShaderSource::Wgsl(particles_wgsl().into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("smooth ambient particles"),
            bind_group_layouts: &[Some(frame_bgl)],
            immediate_size: 0,
        });
        // Premultiplied: framebuffer = particle + framebuffer * (1 - alpha); glows write alpha 0
        // and so add.
        let blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("smooth ambient particles"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_ambient"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: size_of::<ParticleGpu>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &INSTANCE_ATTRS,
                }],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..wgpu::PrimitiveState::default()
            },
            // Tested against the opaque depth (reverse Z), never written.
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Greater),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_ambient"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[
                    Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                    // The particle's motion vector replaces the background's where it shows, so
                    // the temporal upscaler follows it instead of averaging it away.
                    Some(wgpu::ColorTargetState {
                        format: velocity_format,
                        blend: Some(wgpu::BlendState {
                            color: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::SrcAlpha,
                                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                                operation: wgpu::BlendOperation::Add,
                            },
                            alpha: wgpu::BlendComponent::OVER,
                        }),
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                ],
            }),
            multiview_mask: None,
            cache: None,
        });
        let instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("smooth ambient particles"),
            size: (CAPACITY * size_of::<ParticleGpu>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            instances,
            count: 0,
        }
    }

    /// Uploads this frame's tracers and sparks (at most [`MAX_BOLTS`]) and the lightning (its foot,
    /// brightness and pieces) as seen from `cam`, and the particles (as many as fit).
    pub(crate) fn upload(
        &mut self,
        queue: &wgpu::Queue,
        (bolts, cam): (&[Bolt], DVec3),
        lightning: Option<(DVec3, f32, &[ChannelPiece])>,
        particles: &[ParticleInstance],
    ) {
        let bolts = bolts.iter().take(MAX_BOLTS);
        let data: Vec<ParticleGpu> = bolts
            .map(|b| ParticleGpu::bolt(b, cam))
            .chain(lightning.into_iter().flat_map(|(foot, light, pieces)| {
                let foot = (foot - cam).as_vec3();
                pieces
                    .iter()
                    .map(move |p| ParticleGpu::lightning(p, foot, light))
            }))
            .chain(particles.iter().map(ParticleGpu::from))
            .take(CAPACITY)
            .collect();
        self.count = data.len() as u32;
        if !data.is_empty() {
            queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&data));
        }
    }

    /// Particles uploaded for the next draw.
    pub(crate) fn len(&self) -> usize {
        self.count as usize
    }

    /// Whether there is anything to draw.
    pub(crate) fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// GPU bytes held (the instance buffer).
    pub(crate) fn bytes(&self) -> u64 {
        (CAPACITY * size_of::<ParticleGpu>()) as u64
    }

    /// Draws the particles (inside a pass over the HDR frame with the opaque depth attached).
    pub(crate) fn draw(&self, pass: &mut wgpu::RenderPass<'_>, frame: &wgpu::BindGroup) {
        if self.count == 0 {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, frame, &[]);
        pass.set_vertex_buffer(0, self.instances.slice(..));
        pass.draw(0..4, 0..self.count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_instance_matches_the_shader_layout() {
        assert_eq!(size_of::<ParticleGpu>(), 64);
        assert_eq!(super::super::Role::Firefly as u8, 2);
        let after = f32::from(super::super::Role::Firefly as u8) + 1.0;
        assert_eq!(BOLT_ROLE, after);
        assert_eq!(LIGHTNING_ROLE, after + 1.0);
    }

    #[test]
    fn the_particle_shader_validates() {
        let module = naga::front::wgsl::parse_str(&particles_wgsl()).expect("parse");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("valid");
    }
}
