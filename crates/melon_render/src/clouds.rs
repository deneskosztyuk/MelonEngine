//! Volumetric clouds: a raymarch (clouds.wgsl) through a spherical shell
//! above the camera into a half-resolution history per view (one pixel per
//! block x block tile marched per frame, the rest reprojected), composited
//! over the sky by sky.wgsl. Noise textures and the march pipeline are built
//! on first use (clouds_noise.wgsl). Coverage 0 or `CloudQuality::Off` runs
//! nothing and leaves the image unchanged. See AGENTS.md.

use std::cell::Cell;

use bytemuck::{Pod, Zeroable};
use glam::{DMat3, DVec3, Mat4, Vec3, Vec4};
use melon_core::{CloudQuality, CloudSettings};

use crate::{FrameData, gi::ssgi::is_camera_cut};

/// Format of the cloud target: rgb = scattered radiance, a = transmittance.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Format of the per-texel representative distance (< 0: no data).
const DISTANCE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
const NOISE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const BASE_SIZE: u32 = 128;
const DETAIL_SIZE: u32 = 32;
const WEATHER_SIZE: u32 = 1024;
/// The weather noise tile in metres at scale 1 (clouds.wgsl `WEATHER_TILE`).
/// The wind offset wraps by it times the scale; the base (1024 m) and detail
/// (256 m) tiles divide it, so every layer wraps seamlessly.
const WEATHER_TILE_M: f64 = 32768.0;
/// Planet radius in metres (clouds.wgsl: the shell's curvature).
const PLANET_RADIUS: f32 = 6_360_000.0;

/// What one `CloudQuality` costs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CloudParams {
    /// Primary ray steps.
    pub steps: u32,
    /// Steps of each light march toward the sun.
    pub light_steps: u32,
    /// Marches 1 / block^2 of the pixels per frame (a power of two up to 8).
    pub block: u32,
}

/// The one quality table; `None` = no clouds.
pub(crate) fn cloud_params(q: CloudQuality) -> Option<CloudParams> {
    let (steps, light_steps, block) = match q {
        CloudQuality::Off => return None,
        CloudQuality::Low => (24, 3, 8),
        CloudQuality::Medium => (32, 4, 4),
        CloudQuality::High => (48, 4, 4),
    };
    Some(CloudParams {
        steps,
        light_steps,
        block,
    })
}

/// Pixels of the cloud target of a `w` x `h` view: half per axis. Full
/// resolution doubled the history's memory traffic (about 115 MB per frame
/// at 2880 x 1659), which alone cost more than the whole budget on the dev
/// GPU.
pub(crate) fn cloud_size(w: u32, h: u32) -> (u32, u32) {
    (w.div_ceil(2).max(1), h.div_ceil(2).max(1))
}

/// Largest turn of the sun (degrees) the history survives.
const SUN_RESET_DEGREES: f32 = 2.0;

/// The settings that change what the clouds look like in place (the wind
/// only moves them): when one changes the history is dropped.
fn look_key(c: &CloudSettings) -> [f32; 6] {
    [
        c.coverage,
        c.density,
        c.altitude,
        c.thickness,
        c.scale,
        c.cloud_type,
    ]
}

/// Maps (ndc.xy, 1) to a world ray direction: the inverse of the rotation
/// part of `view_proj` (its x, y and w rows over the first three columns),
/// inverted in f64. The eye never enters, so a far eye keeps precise rays.
fn ray_matrix(view_proj: Mat4) -> Mat4 {
    let c = |i: usize| {
        let v = view_proj.col(i);
        DVec3::new(f64::from(v.x), f64::from(v.y), f64::from(v.w))
    };
    let inv = DMat3::from_cols(c(0), c(1), c(2)).inverse();
    let col = |v: DVec3| Vec4::new(v.x as f32, v.y as f32, v.z as f32, 0.0);
    Mat4::from_cols(col(inv.x_axis), col(inv.y_axis), col(inv.z_axis), Vec4::W)
}

/// Halton sequence value of `index` in `base`, in [0, 1).
fn halton(mut index: u32, base: u32) -> f32 {
    let (mut f, mut r) = (1.0, 0.0);
    while index > 0 {
        f /= base as f32;
        r += f * (index % base) as f32;
        index /= base;
    }
    r
}

/// clouds.wgsl `CloudUniform`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CloudUniform {
    /// (ndc.xy, 1) to a world ray direction (`ray_matrix`).
    dir_from_ndc: [[f32; 4]; 4],
    eye: [f32; 3],
    planet_radius: f32,
    /// Coverage, density, base altitude, thickness.
    settings: [f32; 4],
    /// Cloud type, this frame's sub-pixel jitter (x, y), unused.
    look: [f32; 4],
    /// Wind offset in metres (x, z).
    wind: [f32; 2],
    scale: f32,
    frame: u32,
    /// Pixels of the cloud target.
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
    /// Times the march pipeline was built (on first use, once).
    pub pipeline_builds: u32,
    /// Overrides `CloudParams::block` (tests compare update fractions).
    pub block_override: Option<u32>,
    /// Group 0 (camera, light) of the march pipeline.
    frame_layout: wgpu::BindGroupLayout,
    march_layout: wgpu::BindGroupLayout,
    march_pipeline: Option<wgpu::RenderPipeline>,
    /// Fills the pixels a fresh history has not marched (`fs_fill`).
    fill_pipeline: Option<wgpu::RenderPipeline>,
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
    /// Look settings of the last frame (`look_key`).
    look: Cell<Option<[f32; 6]>>,
    /// Direction toward the sun when the history last started.
    sun: Cell<Vec3>,
    /// Slot holding the last frame's final result.
    latest: Cell<usize>,
    /// The frame `update` last counted is the first of a history: `render`
    /// fills the pixels its tile pattern did not march.
    fresh: Cell<bool>,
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
        &self.history[self.latest.get()]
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
            pipeline_builds: 0,
            block_override: None,
            frame_layout: frame_layout.clone(),
            march_layout,
            march_pipeline: None,
            fill_pipeline: None,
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

    /// Builds the march pipeline on the first call.
    fn ensure_pipeline(&mut self) {
        if self.march_pipeline.is_some() {
            return;
        }
        let device = self.device.clone();
        let module =
            device.create_shader_module(wgpu::include_wgsl!("../../../assets/shaders/clouds.wgsl"));
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cloud march pipeline layout"),
            bind_group_layouts: &[Some(&self.frame_layout), Some(&self.march_layout)],
            immediate_size: 0,
        });
        let build = |entry_point: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry_point),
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
                    entry_point: Some(entry_point),
                    compilation_options: Default::default(),
                    targets: &[Some(FORMAT.into()), Some(DISTANCE_FORMAT.into())],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        self.march_pipeline = Some(build("fs_march"));
        self.fill_pipeline = Some(build("fs_fill"));
        self.pipeline_builds += 1;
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
    /// (builds the noise and pipeline on first use). `depth` is the view's
    /// prepass depth.
    pub(crate) fn create_view(
        &mut self,
        width: u32,
        height: u32,
        depth: &wgpu::TextureView,
    ) -> CloudView {
        self.ensure_noise();
        self.ensure_pipeline();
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
            look: Cell::new(None),
            sun: Cell::new(Vec3::ZERO),
            latest: Cell::new(1),
            fresh: Cell::new(false),
        }
    }

    /// Writes `view`'s uniform for this frame and counts it. A camera cut, a
    /// change of the look settings or a sun turned by more than
    /// `SUN_RESET_DEGREES` since the history started drops it (everything
    /// marches, the frame count restarts).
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
        let sun = frame.light.direction.normalize_or_zero();
        let key = look_key(c);
        let sun_kept =
            sun == Vec3::ZERO || view.sun.get().dot(sun) >= SUN_RESET_DEGREES.to_radians().cos();
        let valid = prev.is_some_and(|(m, e)| !is_camera_cut(m, e, frame.view_proj, frame.eye))
            && view.look.get() == Some(key)
            && sun_kept;
        if !valid {
            view.frame.set(0);
            view.sun.set(sun);
        }
        view.look.set(Some(key));
        view.fresh.set(!valid);
        let jitter_index = view.frame.get() % 16 + 1;
        let (prev_view_proj, prev_eye) = prev.unwrap_or((frame.view_proj, frame.eye));
        let uniform = CloudUniform {
            dir_from_ndc: ray_matrix(frame.view_proj).to_cols_array_2d(),
            eye: frame.eye.to_array(),
            planet_radius: PLANET_RADIUS,
            settings: [c.coverage, c.density, c.altitude, c.thickness],
            look: [
                c.cloud_type,
                halton(jitter_index, 2) - 0.5,
                halton(jitter_index, 3) - 0.5,
                0.0,
            ],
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
        // The march writes the slot the last result is not in and reads that one.
        let w = 1 - view.latest.get();
        let pass_into = |encoder: &mut wgpu::CommandEncoder, pipeline, group, slot: usize| {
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
            let (history, distance) = &view.targets[slot];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("melon_render cloud march pass"),
                color_attachments: &[attachment(history), attachment(distance)],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, frame, &[]);
            pass.set_bind_group(1, group, &[]);
            pass.draw(0..3, 0..1);
        };
        let missing = "a view exists only after its pipelines";
        pass_into(
            encoder,
            self.march_pipeline.as_ref().expect(missing),
            &view.march_groups[w],
            w,
        );
        if view.fresh.get() {
            // Reads slot w (the group that reads 1 - (1 - w)), writes the slot
            // the march already consumed.
            pass_into(
                encoder,
                self.fill_pipeline.as_ref().expect(missing),
                &view.march_groups[1 - w],
                1 - w,
            );
            view.latest.set(1 - w);
        } else {
            view.latest.set(w);
        }
    }

    /// Group 1 of the sky pipeline for `view`, or the stand-in that draws
    /// the sky without clouds.
    pub(crate) fn composite<'a>(&'a self, view: Option<&'a CloudView>) -> &'a wgpu::BindGroup {
        view.map_or(&self.no_clouds, |v| &v.composite_groups[v.latest.get()])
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
        assert_eq!(p(CloudQuality::Low), Some((24, 3, 8)));
        assert_eq!(p(CloudQuality::Medium), Some((32, 4, 4)));
        assert_eq!(p(CloudQuality::High), Some((48, 4, 4)));
    }

    #[test]
    fn cloud_target_is_half_the_view_rounded_up() {
        assert_eq!(cloud_size(2880, 1659), (1440, 830));
        assert_eq!(cloud_size(64, 64), (32, 32));
        assert_eq!(cloud_size(1, 1), (1, 1));
    }

    #[test]
    fn ray_matrix_gives_the_pixel_ray_without_the_eye() {
        // A camera 1e5 m from the origin: the ray through the screen centre
        // is the view direction, and a corner ray matches the projection.
        let camera = melon_core::Camera {
            eye: Vec3::new(1.0e5, 40.0, -3.0e4),
            center: Vec3::new(1.0e5 + 3.0, 44.0, -3.0e4 + 4.0),
            aspect: 1.5,
            ..Default::default()
        };
        let m = ray_matrix(camera.view_proj());
        let ray = |ndc: glam::Vec2| {
            (m * Vec4::new(ndc.x, ndc.y, 1.0, 0.0))
                .truncate()
                .normalize()
        };
        let centre = ray(glam::Vec2::ZERO);
        assert!(centre.dot(camera.forward()) > 0.99999, "{centre}");
        let corner = ray(glam::Vec2::new(1.0, -1.0));
        let want = camera.forward()
            + camera.right() * (camera.fov_y_radians / 2.0).tan() * camera.aspect
            - camera.right().cross(camera.forward()) * (camera.fov_y_radians / 2.0).tan();
        assert!(corner.dot(want.normalize()) > 0.99999, "{corner} vs {want}");
    }

    #[test]
    fn halton_is_in_range_and_spreads() {
        let xs: Vec<f32> = (1..=16).map(|i| halton(i, 2)).collect();
        assert!(xs.iter().all(|x| (0.0..1.0).contains(x)));
        assert_eq!((xs[0], xs[1], xs[2]), (0.5, 0.25, 0.75));
    }

    #[test]
    fn uniform_sizes_match_the_shader_layout() {
        assert_eq!(std::mem::size_of::<CloudUniform>(), 240);
        assert_eq!(std::mem::size_of::<CloudCompositeUniform>(), 16);
    }
}
