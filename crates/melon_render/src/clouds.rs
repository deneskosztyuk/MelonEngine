//! Volumetric clouds: a raymarch (clouds.wgsl) through a spherical shell
//! above the camera into a quarter-resolution target per view, composited
//! over the sky by sky.wgsl. Noise textures are generated once on the GPU
//! (clouds_noise.wgsl). Coverage 0 or `CloudQuality::Off` runs nothing and
//! leaves the image unchanged. See AGENTS.md.

use std::cell::Cell;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use melon_core::CloudQuality;

use crate::{FrameData, gi::ssgi::is_camera_cut};

/// Format of the cloud target: rgb = scattered radiance, a = transmittance.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Format of the per-texel representative distance (< 0: no data).
const DISTANCE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
const NOISE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const BASE_SIZE: u32 = 128;
const DETAIL_SIZE: u32 = 32;
const WEATHER_SIZE: u32 = 512;
/// The weather noise tile in metres at scale 1 (clouds.wgsl `WEATHER_TILE`).
/// The wind offset wraps by it times the scale; the base (4096 m) and detail
/// (512 m) tiles divide it, so every layer wraps seamlessly.
const WEATHER_TILE_M: f64 = 16384.0;
/// Planet radius in metres (clouds.wgsl: the shell's curvature).
const PLANET_RADIUS: f32 = 6_360_000.0;

/// What one `CloudQuality` costs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CloudParams {
    /// Primary ray steps.
    pub steps: u32,
    /// Steps of each light march toward the sun.
    pub light_steps: u32,
    /// Update 1 / block^2 of the texels per frame (1, 2 or 4).
    pub block: u32,
}

/// The one quality table; `None` = no clouds.
pub(crate) fn cloud_params(q: CloudQuality) -> Option<CloudParams> {
    let (steps, light_steps, block) = match q {
        CloudQuality::Off => return None,
        CloudQuality::Low => (32, 4, 4),
        CloudQuality::Medium => (48, 5, 2),
        CloudQuality::High => (64, 6, 1),
    };
    Some(CloudParams {
        steps,
        light_steps,
        block,
    })
}

/// Texels of the cloud target of a `w` x `h` view: a quarter per axis.
pub(crate) fn cloud_size(w: u32, h: u32) -> (u32, u32) {
    (w.div_ceil(4).max(1), h.div_ceil(4).max(1))
}

/// clouds.wgsl `CloudUniform`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CloudUniform {
    inv_view_proj: [[f32; 4]; 4],
    eye: [f32; 3],
    planet_radius: f32,
    /// Coverage, density, base altitude, thickness.
    settings: [f32; 4],
    /// Wind offset in metres (x, z).
    wind: [f32; 2],
    scale: f32,
    frame: u32,
    /// Texels of the cloud target.
    size: [f32; 2],
    steps: u32,
    light_steps: u32,
    /// Last frame's camera (reprojection).
    prev_view_proj: [[f32; 4]; 4],
    prev_eye: [f32; 3],
    history_valid: u32,
    block: u32,
    has_depth: u32,
    _pad: [u32; 2],
}

/// sky.wgsl `CloudComposite`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CloudCompositeUniform {
    enabled: u32,
    _pad: [u32; 3],
}

/// The generated noise textures.
struct Noise {
    base: wgpu::TextureView,
    detail: wgpu::TextureView,
    weather: wgpu::TextureView,
}

/// The cloud passes (shared by every view) and what the sky composites in
/// views without clouds.
pub(crate) struct Clouds {
    device: wgpu::Device,
    queue: wgpu::Queue,
    noise: Option<Noise>,
    /// Times the noise was generated (it is built on first use, once).
    pub noise_builds: u32,
    /// Overrides `CloudParams::block` (tests compare update fractions).
    pub block_override: Option<u32>,
    march_layout: wgpu::BindGroupLayout,
    march_pipeline: wgpu::RenderPipeline,
    noise_sampler: wgpu::Sampler,
    /// Linear clamp: the history reprojection and the sky's upsample.
    composite_sampler: wgpu::Sampler,
    /// Group 1 of the sky pipeline.
    pub(crate) composite_layout: wgpu::BindGroupLayout,
    composite_on: wgpu::Buffer,
    /// `enabled = 0`: the sky draws as without clouds.
    no_clouds: wgpu::BindGroup,
}

/// One view's cloud history, uniform and bind groups. Frame parity p writes
/// `history[p]` / `distance[p]` and reads the other pair.
pub(crate) struct CloudView {
    // Read by tests only; the views below keep the textures alive.
    #[cfg_attr(not(test), allow(dead_code))]
    history: [wgpu::Texture; 2],
    /// Marching pass output views: [parity] -> (history, distance).
    targets: [(wgpu::TextureView, wgpu::TextureView); 2],
    uniform: wgpu::Buffer,
    march_groups: [wgpu::BindGroup; 2],
    composite_groups: [wgpu::BindGroup; 2],
    size: (u32, u32),
    /// Frames since the history started (jitter, update order, parity).
    frame: Cell<u32>,
    /// Camera of the last frame (`None`: no history).
    prev: Cell<Option<(Mat4, Vec3)>>,
}

impl CloudView {
    /// Frames since the history started (a reset starts from 0).
    #[cfg(test)]
    pub(crate) fn frames(&self) -> u32 {
        self.frame.get()
    }

    /// The texture the last frame's result is in.
    #[cfg(test)]
    pub(crate) fn latest(&self) -> &wgpu::Texture {
        &self.history[self.latest_slot()]
    }

    /// Parity of the frame `update` last counted.
    fn latest_slot(&self) -> usize {
        (self.frame.get().wrapping_sub(1) % 2) as usize
    }
}

fn entry(binding: u32, ty: wgpu::BindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty,
        count: None,
    }
}

fn float_texture(dim: wgpu::TextureViewDimension) -> wgpu::BindingType {
    wgpu::BindingType::Texture {
        sample_type: wgpu::TextureSampleType::Float { filterable: true },
        view_dimension: dim,
        multisampled: false,
    }
}

const UNIFORM: wgpu::BindingType = wgpu::BindingType::Buffer {
    ty: wgpu::BufferBindingType::Uniform,
    has_dynamic_offset: false,
    min_binding_size: None,
};

fn sampler(device: &wgpu::Device, label: &str, address: wgpu::AddressMode) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some(label),
        address_mode_u: address,
        address_mode_v: address,
        address_mode_w: address,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    })
}

impl Clouds {
    /// `frame_layout` is group 0 (camera, light) of the march.
    pub(crate) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        use wgpu::TextureViewDimension::{D2, D3};
        let march_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cloud march bind group layout"),
            entries: &[
                entry(0, float_texture(D3)),
                entry(1, float_texture(D3)),
                entry(2, float_texture(D2)),
                entry(
                    3,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
                entry(4, UNIFORM),
                entry(5, float_texture(D2)),
                entry(
                    6,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: D2,
                        multisampled: false,
                    },
                ),
                entry(
                    7,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: D2,
                        multisampled: false,
                    },
                ),
                entry(
                    8,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
            ],
        });
        let composite_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cloud composite bind group layout"),
            entries: &[
                entry(0, float_texture(D2)),
                entry(
                    1,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
                entry(2, UNIFORM),
            ],
        });
        let module =
            device.create_shader_module(wgpu::include_wgsl!("../../../assets/shaders/clouds.wgsl"));
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cloud march pipeline layout"),
            bind_group_layouts: &[Some(frame_layout), Some(&march_layout)],
            immediate_size: 0,
        });
        let march_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("melon_render cloud march pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_march"),
                compilation_options: Default::default(),
                targets: &[Some(FORMAT.into()), Some(DISTANCE_FORMAT.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let composite_sampler = sampler(
            device,
            "cloud composite sampler",
            wgpu::AddressMode::ClampToEdge,
        );
        let uniform = |enabled| {
            wgpu::util::DeviceExt::create_buffer_init(
                device,
                &wgpu::util::BufferInitDescriptor {
                    label: Some("cloud composite uniform"),
                    contents: bytemuck::bytes_of(&CloudCompositeUniform {
                        enabled,
                        _pad: [0; 3],
                    }),
                    usage: wgpu::BufferUsages::UNIFORM,
                },
            )
        };
        let composite_on = uniform(1);
        let stand_in = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("cloud stand-in"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let off = uniform(0);
        let no_clouds = composite_group(
            device,
            &composite_layout,
            &stand_in,
            &composite_sampler,
            &off,
        );
        Self {
            device: device.clone(),
            queue: queue.clone(),
            noise: None,
            noise_builds: 0,
            block_override: None,
            march_layout,
            march_pipeline,
            noise_sampler: sampler(device, "cloud noise sampler", wgpu::AddressMode::Repeat),
            composite_sampler,
            composite_layout,
            composite_on,
            no_clouds,
        }
    }

    /// Generates the noise textures on the first call.
    fn ensure_noise(&mut self) -> &Noise {
        if self.noise.is_none() {
            self.noise = Some(self.build_noise());
            self.noise_builds += 1;
        }
        self.noise.as_ref().expect("built above")
    }

    fn build_noise(&self) -> Noise {
        let device = &self.device;
        let module = device.create_shader_module(wgpu::include_wgsl!(
            "../../../assets/shaders/clouds_noise.wgsl"
        ));
        let texture = |label, size: (u32, u32, u32), dimension| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: size.2,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension,
                format: NOISE_FORMAT,
                usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        use wgpu::TextureDimension::{D2, D3};
        let base = texture("cloud base noise", (BASE_SIZE, BASE_SIZE, BASE_SIZE), D3);
        let detail = texture(
            "cloud detail noise",
            (DETAIL_SIZE, DETAIL_SIZE, DETAIL_SIZE),
            D3,
        );
        let weather = texture("cloud weather noise", (WEATHER_SIZE, WEATHER_SIZE, 1), D2);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("cloud noise"),
        });
        for (entry_point, target, binding, groups) in [
            (
                "cs_base",
                &base,
                0,
                (BASE_SIZE / 4, BASE_SIZE / 4, BASE_SIZE / 4),
            ),
            (
                "cs_detail",
                &detail,
                0,
                (DETAIL_SIZE / 4, DETAIL_SIZE / 4, DETAIL_SIZE / 4),
            ),
            (
                "cs_weather",
                &weather,
                1,
                (WEATHER_SIZE / 8, WEATHER_SIZE / 8, 1),
            ),
        ] {
            let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry_point),
                layout: None,
                module: &module,
                entry_point: Some(entry_point),
                compilation_options: Default::default(),
                cache: None,
            });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(entry_point),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[wgpu::BindGroupEntry {
                    binding,
                    resource: wgpu::BindingResource::TextureView(
                        &target.create_view(&Default::default()),
                    ),
                }],
            });
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some(entry_point),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(groups.0, groups.1, groups.2);
        }
        self.queue.submit([encoder.finish()]);
        tracing::debug!("cloud noise generated");
        Noise {
            base: base.create_view(&Default::default()),
            detail: detail.create_view(&Default::default()),
            weather: weather.create_view(&Default::default()),
        }
    }

    /// The history, uniform and bind groups of a `width` x `height` view
    /// (builds the noise on first use). `depth` is the view's prepass depth.
    pub(crate) fn create_view(
        &mut self,
        width: u32,
        height: u32,
        depth: &wgpu::TextureView,
    ) -> CloudView {
        self.ensure_noise();
        let noise = self.noise.as_ref().expect("built above");
        let size = cloud_size(width, height);
        let texture = |label, format| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            })
        };
        let history = [0, 1].map(|_| texture("cloud history", FORMAT));
        let distance = [0, 1].map(|_| texture("cloud distance", DISTANCE_FORMAT));
        let view = |t: &wgpu::Texture| t.create_view(&Default::default());
        let history_views = [view(&history[0]), view(&history[1])];
        let distance_views = [view(&distance[0]), view(&distance[1])];
        let uniform = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cloud uniform"),
            size: std::mem::size_of::<CloudUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let texture_entry = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        let march_groups = [0, 1].map(|p| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("cloud march bind group"),
                layout: &self.march_layout,
                entries: &[
                    texture_entry(0, &noise.base),
                    texture_entry(1, &noise.detail),
                    texture_entry(2, &noise.weather),
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Sampler(&self.noise_sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: uniform.as_entire_binding(),
                    },
                    texture_entry(5, &history_views[1 - p]),
                    texture_entry(6, &distance_views[1 - p]),
                    texture_entry(7, depth),
                    wgpu::BindGroupEntry {
                        binding: 8,
                        resource: wgpu::BindingResource::Sampler(&self.composite_sampler),
                    },
                ],
            })
        });
        let composite_groups = [0, 1].map(|p| {
            composite_group(
                &self.device,
                &self.composite_layout,
                &history_views[p],
                &self.composite_sampler,
                &self.composite_on,
            )
        });
        let [h0, h1] = history_views;
        let [d0, d1] = distance_views;
        CloudView {
            history,
            targets: [(h0, d0), (h1, d1)],
            uniform,
            march_groups,
            composite_groups,
            size,
            frame: Cell::new(0),
            prev: Cell::new(None),
        }
    }

    /// Writes `view`'s uniform for this frame and counts it. A camera cut
    /// drops the history (everything marches, the frame count restarts).
    /// `has_depth`: the frame has a prepass to skip covered texels with.
    pub(crate) fn update(
        &self,
        view: &CloudView,
        frame: &FrameData,
        params: CloudParams,
        has_depth: bool,
    ) {
        let c = &frame.environment.clouds;
        let wind = melon_core::wind_offset(c, frame.time, WEATHER_TILE_M * f64::from(c.scale));
        let prev = view.prev.take();
        let valid = prev.is_some_and(|(m, e)| !is_camera_cut(m, e, frame.view_proj, frame.eye));
        if !valid {
            view.frame.set(0);
        }
        let (prev_view_proj, prev_eye) = prev.unwrap_or((frame.view_proj, frame.eye));
        let uniform = CloudUniform {
            inv_view_proj: Mat4::inverse(&frame.view_proj).to_cols_array_2d(),
            eye: frame.eye.to_array(),
            planet_radius: PLANET_RADIUS,
            settings: [c.coverage, c.density, c.altitude, c.thickness],
            wind: wind.to_array(),
            scale: c.scale,
            frame: view.frame.get(),
            size: [view.size.0 as f32, view.size.1 as f32],
            steps: params.steps,
            light_steps: params.light_steps,
            prev_view_proj: prev_view_proj.to_cols_array_2d(),
            prev_eye: prev_eye.to_array(),
            history_valid: u32::from(valid),
            block: self.block_override.unwrap_or(params.block),
            has_depth: u32::from(has_depth),
            _pad: [0; 2],
        };
        self.queue
            .write_buffer(&view.uniform, 0, bytemuck::bytes_of(&uniform));
        view.prev.set(Some((frame.view_proj, frame.eye)));
        view.frame.set(view.frame.get().wrapping_add(1));
    }

    /// The march pass into `view`. `frame` is group 0 (camera, light).
    pub(crate) fn render(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::BindGroup,
        view: &CloudView,
    ) {
        // `update` counted this frame: its parity picks the history it writes.
        let p = view.latest_slot();
        let attachment = |view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    // The fullscreen triangle overwrites every texel.
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })
        };
        let (history, distance) = &view.targets[p];
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("melon_render cloud march pass"),
            color_attachments: &[attachment(history), attachment(distance)],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.march_pipeline);
        pass.set_bind_group(0, frame, &[]);
        pass.set_bind_group(1, &view.march_groups[p], &[]);
        pass.draw(0..3, 0..1);
    }

    /// Group 1 of the sky pipeline for `view`, or the stand-in that draws
    /// the sky without clouds.
    pub(crate) fn composite<'a>(&'a self, view: Option<&'a CloudView>) -> &'a wgpu::BindGroup {
        view.map_or(&self.no_clouds, |v| &v.composite_groups[v.latest_slot()])
    }
}

fn composite_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    texture: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    uniform: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("cloud composite bind group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(texture),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: uniform.as_entire_binding(),
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_table() {
        let p = |q| cloud_params(q).map(|p| (p.steps, p.light_steps, p.block));
        assert_eq!(p(CloudQuality::Off), None);
        assert_eq!(p(CloudQuality::Low), Some((32, 4, 4)));
        assert_eq!(p(CloudQuality::Medium), Some((48, 5, 2)));
        assert_eq!(p(CloudQuality::High), Some((64, 6, 1)));
    }

    #[test]
    fn cloud_target_is_a_quarter_rounded_up() {
        assert_eq!(cloud_size(2880, 1659), (720, 415));
        assert_eq!(cloud_size(64, 64), (16, 16));
        assert_eq!(cloud_size(1, 1), (1, 1));
    }

    #[test]
    fn uniform_sizes_match_the_shader_layout() {
        assert_eq!(std::mem::size_of::<CloudUniform>(), 224);
        assert_eq!(std::mem::size_of::<CloudCompositeUniform>(), 16);
    }
}
