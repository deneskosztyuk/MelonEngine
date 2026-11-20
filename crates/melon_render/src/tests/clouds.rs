//! GPU checks of the volumetric clouds (run by `gpu_tests`; winit allows one
//! event loop per process, so they are not `#[test]`s of their own).

use super::*;
use melon_core::{CloudQuality, CloudSettings, Environment, RenderQuality};

fn clouds_env(coverage: f32) -> Environment {
    Environment {
        clouds: CloudSettings {
            coverage,
            ..Default::default()
        },
        ..plain_environment()
    }
}

/// Looks up at 53 degrees; the slab (see `slab`) fills the middle of the view.
fn sky_camera() -> melon_core::Camera {
    melon_core::Camera {
        eye: glam::Vec3::new(0.0, 1.6, 0.0),
        center: glam::Vec3::new(0.0, 9.6, 6.0),
        aspect: 1.0,
        ..Default::default()
    }
}

/// A sun `elevation` degrees above the horizon, toward +Z.
fn sun(elevation: f32) -> melon_core::Light {
    let e = elevation.to_radians();
    melon_core::Light {
        direction: -glam::Vec3::new(0.0, e.sin(), e.cos()),
        ..Default::default()
    }
}

fn frame_of(
    models: &[(glam::Mat4, melon_core::Handle<melon_core::Model>)],
    light: melon_core::Light,
    environment: Environment,
    clouds: CloudQuality,
) -> FrameData {
    let camera = sky_camera();
    FrameData {
        view_proj: camera.view_proj(),
        eye: camera.eye,
        light,
        environment,
        quality: RenderQuality {
            gi_mode: melon_core::GiMode::Off,
            clouds,
            ..Default::default()
        },
        models: models.to_vec(),
        ..Default::default()
    }
}

/// A slab of cube above the camera, in the middle of the view.
fn slab(
    server: &mut melon_core::AssetServer,
) -> Vec<(glam::Mat4, melon_core::Handle<melon_core::Model>)> {
    let cube: melon_core::Handle<melon_core::Model> = server.load("builtin:cube");
    vec![(
        glam::Mat4::from_scale_rotation_translation(
            glam::Vec3::new(3.0, 0.2, 3.0),
            glam::Quat::IDENTITY,
            glam::Vec3::new(0.0, 6.6, 3.75),
        ),
        cube,
    )]
}

fn server_at(offset: u32) -> melon_core::AssetServer {
    fresh_ids_server(repo_server().root().to_path_buf(), offset)
}

/// One `render_scene` per frame into `target`; the last frame's pixels.
fn render(
    r: &mut Renderer,
    server: &mut melon_core::AssetServer,
    target: &mut ViewportTarget,
    frames: &[FrameData],
) -> Vec<u8> {
    r.model_cache = ModelCache::new(&r.scene);
    for (i, frame) in frames.iter().enumerate() {
        let mut encoder = r
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        r.render_scene(&mut encoder, frame, server, target, &[], &[]);
        if i + 1 == frames.len() {
            return read_back(r.device(), r.queue(), encoder, &target.color_texture);
        }
        r.queue().submit([encoder.finish()]);
    }
    panic!("render needs a frame")
}

fn fresh_target(r: &Renderer) -> ViewportTarget {
    r.create_viewport_target(winit::dpi::PhysicalSize::new(TEST_SIZE, TEST_SIZE))
}

/// The cloud texture of `target` as RGBA f32 texels.
fn read_clouds(r: &Renderer, target: &ViewportTarget) -> Vec<[f32; 4]> {
    let texture = target.clouds.as_ref().expect("a cloud view").latest();
    let row = texture.width() * 8;
    let padded = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = r.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("cloud readback"),
        size: u64::from(padded * texture.height()),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = r
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    r.queue().submit([encoder.finish()]);
    buffer.map_async(wgpu::MapMode::Read, .., |res| res.expect("map failed"));
    r.device()
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll failed");
    let data = buffer.get_mapped_range(..);
    data.chunks(padded as usize)
        .flat_map(|rowdata| rowdata[..row as usize].chunks(8))
        .map(|t| {
            let h = |i: usize| half::f16::from_le_bytes([t[i], t[i + 1]]).to_f32();
            [h(0), h(2), h(4), h(6)]
        })
        .collect()
}

pub(super) fn check_zero_coverage_is_bit_identical(r: &mut Renderer) -> Result<(), String> {
    let mut server = server_at(7000);
    let models = slab(&mut server);
    let mut image = |clouds, coverage| {
        let frames: Vec<_> = (0..3)
            .map(|_| frame_of(&models, sun(40.0), clouds_env(coverage), clouds))
            .collect();
        let mut target = fresh_target(r);
        render(r, &mut server, &mut target, &frames)
    };
    let high_none = image(CloudQuality::High, 0.0);
    let off_half = image(CloudQuality::Off, 0.5);
    let off_none = image(CloudQuality::Off, 0.0);
    if high_none != off_none || off_half != off_none {
        return Err(format!(
            "zero_coverage_is_bit_identical: {} / {} pixels differ",
            differing(&high_none, &off_none),
            differing(&off_half, &off_none)
        ));
    }
    Ok(())
}

pub(super) fn check_clouds_change_only_the_sky(r: &mut Renderer) -> Result<(), String> {
    let mut server = server_at(7100);
    let models = slab(&mut server);
    let mut image = |coverage| {
        let frames: Vec<_> = (0..2)
            .map(|_| frame_of(&models, sun(40.0), clouds_env(coverage), CloudQuality::High))
            .collect();
        let mut target = fresh_target(r);
        render(r, &mut server, &mut target, &frames)
    };
    let clear = image(0.0);
    let cloudy = image(1.0);
    let middle = |pixels: &[u8]| -> Vec<[u8; 4]> {
        (28..36)
            .flat_map(|y| (28..36).map(move |x| (x, y)))
            .map(|(x, y)| {
                let i = ((y * TEST_SIZE + x) * 4) as usize;
                [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
            })
            .collect()
    };
    if middle(&clear) != middle(&cloudy) {
        return Err("clouds_change_only_the_sky: slab pixels changed".into());
    }
    let changed = differing(&clear, &cloudy);
    if changed < 200 {
        return Err(format!(
            "clouds_change_only_the_sky: only {changed} sky pixels changed"
        ));
    }
    Ok(())
}

pub(super) fn check_quality_off_runs_no_pass(r: &mut Renderer) -> Result<(), String> {
    let mut server = server_at(7200);
    let models = slab(&mut server);
    let mut target = fresh_target(r);
    let frame = frame_of(&models, sun(40.0), clouds_env(1.0), CloudQuality::Off);
    let started = std::time::Instant::now();
    // Longer than two timing windows, so no earlier cloud frame is averaged in.
    while started.elapsed() < std::time::Duration::from_millis(2500) {
        render(r, &mut server, &mut target, std::slice::from_ref(&frame));
        r.device().poll(wgpu::PollType::Poll).ok();
    }
    if target.clouds.is_some() {
        return Err("quality_off_runs_no_pass: a CloudView exists".into());
    }
    if r.timings().clouds.is_some() {
        return Err(format!(
            "quality_off_runs_no_pass: timings {:?}",
            r.timings().clouds
        ));
    }
    Ok(())
}

pub(super) fn check_noise_is_built_once(r: &mut Renderer) -> Result<(), String> {
    let mut server = server_at(7300);
    let models = slab(&mut server);
    let mut target = fresh_target(r);
    let frames: Vec<_> = [
        CloudQuality::High,
        CloudQuality::High,
        CloudQuality::High,
        CloudQuality::Low,
        CloudQuality::Medium,
    ]
    .into_iter()
    .map(|q| frame_of(&models, sun(40.0), clouds_env(0.6), q))
    .collect();
    render(r, &mut server, &mut target, &frames);
    let builds = r.scene.clouds.noise_builds;
    if builds != 1 {
        return Err(format!("noise_is_built_once: {builds} builds"));
    }
    Ok(())
}

pub(super) fn check_clouds_are_finite_for_any_sun(r: &mut Renderer) -> Result<(), String> {
    let mut server = server_at(7400);
    let models = slab(&mut server);
    let behind = melon_core::Light {
        direction: glam::Vec3::new(0.0, -0.5, 1.0).normalize(),
        ..Default::default()
    };
    let suns = [
        sun(-10.0),
        sun(0.0),
        sun(0.5),
        sun(90.0),
        melon_core::Light {
            direction: glam::Vec3::NEG_Y,
            ..Default::default()
        },
        behind,
    ];
    let mut seen_cloud = false;
    for (i, light) in suns.into_iter().enumerate() {
        let mut target = fresh_target(r);
        let frames: Vec<_> = (0..2)
            .map(|_| frame_of(&models, light, clouds_env(1.0), CloudQuality::High))
            .collect();
        render(r, &mut server, &mut target, &frames);
        for t in &read_clouds(r, &target) {
            let bad = !t.iter().all(|c| c.is_finite())
                || !(0.0..=1.001).contains(&t[3])
                || t[..3].iter().any(|&c| c < 0.0);
            if bad {
                return Err(format!(
                    "clouds_are_finite_for_any_sun: sun {i}: texel {t:?}"
                ));
            }
            seen_cloud |= t[3] < 0.9;
        }
    }
    if !seen_cloud {
        return Err("clouds_are_finite_for_any_sun: coverage 1 left the sky clear".into());
    }
    Ok(())
}

pub(super) fn check_thumbnail_draws_no_clouds(r: &mut Renderer) -> Result<(), String> {
    let mut server = server_at(7500);
    let models = slab(&mut server);
    let mut aux = |coverage| {
        r.model_cache = ModelCache::new(&r.scene);
        let mut target = fresh_target(r);
        let frame = frame_of(&models, sun(40.0), clouds_env(coverage), CloudQuality::High);
        let mut encoder = r
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        r.record_view(
            &mut encoder,
            &frame,
            &mut server,
            &mut target,
            View::Auxiliary,
        );
        let pixels = read_back(r.device(), r.queue(), encoder, &target.color_texture);
        (pixels, target.clouds.is_some())
    };
    let (clear, _) = aux(0.0);
    let (cloudy, has_view) = aux(1.0);
    if has_view || clear != cloudy {
        return Err(format!(
            "thumbnail_draws_no_clouds: view {has_view}, {} pixels differ",
            differing(&clear, &cloudy)
        ));
    }
    Ok(())
}
