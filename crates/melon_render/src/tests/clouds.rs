//! GPU checks of the volumetric clouds (run by `gpu_tests`; winit allows one
//! event loop per process, so they are not `#[test]`s of their own).

use super::*;
use crate::clouds::CloudView;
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
            glam::Vec3::new(4.0, 0.2, 4.0),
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
    let builds_before = (r.scene.clouds.noise_builds, r.scene.clouds.pipeline_builds);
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
    // A project that never turns clouds on builds neither noise nor pipeline.
    let builds_after = (r.scene.clouds.noise_builds, r.scene.clouds.pipeline_builds);
    if builds_after != builds_before {
        return Err(format!(
            "zero_coverage_is_bit_identical: built {builds_before:?} -> {builds_after:?} without clouds"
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
    let builds = (r.scene.clouds.noise_builds, r.scene.clouds.pipeline_builds);
    if builds != (1, 1) {
        return Err(format!(
            "noise_is_built_once: {builds:?} noise / pipeline builds"
        ));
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
    // A hand-written .env with zero scale / thickness and negative density.
    let wild = melon_core::EnvironmentAsset {
        clouds: melon_core::environment_asset::CloudsSection {
            coverage: 1.0,
            scale: 0.0,
            thickness: 0.0,
            density: -1.0,
            altitude: -100.0,
            wind_speed: f32::NAN,
            ..Default::default()
        },
        ..Default::default()
    };
    let environment = Environment {
        clouds: wild.environment(None).clouds,
        ..plain_environment()
    };
    let mut target = fresh_target(r);
    let frames: Vec<_> = (0..2)
        .map(|_| frame_of(&models, sun(40.0), environment, CloudQuality::High))
        .collect();
    render(r, &mut server, &mut target, &frames);
    for t in &read_clouds(r, &target) {
        if !t.iter().all(|c| c.is_finite()) || !(0.0..=1.001).contains(&t[3]) {
            return Err(format!(
                "clouds_are_finite_for_any_sun: wild settings: texel {t:?}"
            ));
        }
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

/// `frame` seen from `camera`.
fn seen_from(mut frame: FrameData, camera: melon_core::Camera) -> FrameData {
    frame.view_proj = camera.view_proj();
    frame.eye = camera.eye;
    frame
}

/// A static camera, 64 frames: marching 1 / 16 of the pixels per frame ends
/// at what marching every pixel every frame gives.
pub(super) fn check_static_camera_converges_to_the_full_march(
    r: &mut Renderer,
) -> Result<(), String> {
    let mut server = server_at(7600);
    let models = slab(&mut server);
    let mut image = |block, coverage| {
        r.scene.clouds.block_override = Some(block);
        let frames: Vec<_> = (0..64)
            .map(|_| frame_of(&models, sun(40.0), clouds_env(coverage), CloudQuality::High))
            .collect();
        let mut target = fresh_target(r);
        render(r, &mut server, &mut target, &frames)
    };
    let full = image(1, 0.8);
    let sparse = image(4, 0.8);
    let clear = image(1, 0.0);
    r.scene.clouds.block_override = None;
    // The comparison must have clouds to compare.
    let visible = differing(&full, &clear);
    if visible < 200 {
        return Err(format!(
            "static_camera_converges_to_the_full_march: only {visible} cloudy pixels"
        ));
    }
    let diffs: Vec<u32> = full
        .chunks(4)
        .zip(sparse.chunks(4))
        .flat_map(|(a, b)| (0..3).map(move |i| u32::from(a[i].abs_diff(b[i]))))
        .collect();
    let mean = diffs.iter().sum::<u32>() as f32 / diffs.len() as f32;
    let max = diffs.iter().copied().max().unwrap_or(0);
    if mean >= 1.0 || max >= 16 {
        return Err(format!(
            "static_camera_converges_to_the_full_march: mean {mean}, max {max}"
        ));
    }
    Ok(())
}

/// A still camera and still wind: the sky must not shimmer. After the history
/// converged (8 rounds of marches, so the running mean reached its floor), the change of cloud pixels from one frame to the next stays
/// under mean 0.5 / p99 3 / max 16 (sRGB 0-255, over the colour channels);
/// every pixel marches again every block^2 frames, so the check runs two
/// full rounds at each quality.
pub(super) fn check_still_sky_does_not_shimmer(r: &mut Renderer) -> Result<(), String> {
    let mut server = server_at(7900);
    let wind_free = |coverage| {
        let mut env = clouds_env(coverage);
        env.clouds.wind_speed = 0.0;
        env
    };
    for (quality, block) in [
        (CloudQuality::Low, 8),
        (CloudQuality::Medium, 4),
        (CloudQuality::High, 4),
    ] {
        let round = block * block;
        let frame = |coverage| frame_of(&[], sun(30.0), wind_free(coverage), quality);
        let warm: Vec<_> = (0..round * 8).map(|_| frame(0.8)).collect();
        let mut target = fresh_target(r);
        let mut prev = render(r, &mut server, &mut target, &warm);
        let mut bare_target = fresh_target(r);
        let bare = render(r, &mut server, &mut bare_target, &[frame(0.0)]);
        let mut diffs = Vec::new();
        for _ in 0..round * 2 {
            let now = render(r, &mut server, &mut target, &[frame(0.8)]);
            for ((a, b), c) in prev.chunks(4).zip(now.chunks(4)).zip(bare.chunks(4)) {
                // Pixels with cloud on them.
                if (0..3).any(|i| b[i].abs_diff(c[i]) > 2) {
                    diffs.extend((0..3).map(|i| u32::from(a[i].abs_diff(b[i]))));
                }
            }
            prev = now;
        }
        if diffs.len() < 3000 {
            return Err(format!(
                "still_sky: {quality:?}: only {} cloud values",
                diffs.len()
            ));
        }
        diffs.sort_unstable();
        let mean = diffs.iter().sum::<u32>() as f32 / diffs.len() as f32;
        let p99 = diffs[diffs.len() * 99 / 100];
        let max = diffs[diffs.len() - 1];
        if mean >= 0.5 || p99 >= 3 || max >= 16 {
            return Err(format!(
                "still_sky: {quality:?}: mean {mean}, p99 {p99}, max {max}"
            ));
        }
    }
    Ok(())
}

pub(super) fn check_camera_cut_resets_the_history(r: &mut Renderer) -> Result<(), String> {
    let mut server = server_at(7700);
    let models = slab(&mut server);
    let turned = melon_core::Camera {
        center: glam::Vec3::new(6.0, 9.6, 0.0),
        ..sky_camera()
    };
    let frame = |camera| {
        seen_from(
            frame_of(&models, sun(40.0), clouds_env(0.6), CloudQuality::High),
            camera,
        )
    };
    let mut frames: Vec<_> = (0..6).map(|_| frame(sky_camera())).collect();
    frames.push(frame(turned));
    let mut target = fresh_target(r);
    let after_cut = render(r, &mut server, &mut target, &frames);
    let mut target = fresh_target(r);
    let fresh = render(r, &mut server, &mut target, &[frame(turned)]);
    if after_cut != fresh {
        return Err(format!(
            "camera_cut_resets_the_history: {} pixels differ from a fresh view",
            differing(&after_cut, &fresh)
        ));
    }
    Ok(())
}

/// Pixels where six `steady` frames then one `after` frame differ from a
/// fresh view's first `after` frame (0: the history was dropped).
fn resets(
    r: &mut Renderer,
    server: &mut melon_core::AssetServer,
    steady: &dyn Fn() -> FrameData,
    after: &dyn Fn() -> FrameData,
) -> usize {
    let mut all: Vec<_> = (0..6).map(|_| steady()).collect();
    all.push(after());
    let mut target = fresh_target(r);
    let kept = render(r, server, &mut target, &all);
    let mut target = fresh_target(r);
    let fresh = render(r, server, &mut target, &[after()]);
    differing(&kept, &fresh)
}

pub(super) fn check_look_change_resets_the_history(r: &mut Renderer) -> Result<(), String> {
    let mut server = server_at(8100);
    let models = slab(&mut server);
    let frame = |coverage, cloud_type| {
        let mut env = clouds_env(coverage);
        env.clouds.cloud_type = cloud_type;
        frame_of(&models, sun(40.0), env, CloudQuality::High)
    };
    let steady = || frame(0.6, 0.5);
    let coverage = resets(r, &mut server, &steady, &|| frame(0.7, 0.5));
    let kind = resets(r, &mut server, &steady, &|| frame(0.6, 0.9));
    if coverage != 0 || kind != 0 {
        return Err(format!(
            "look_change_resets_the_history: {coverage} / {kind} pixels differ from a fresh view"
        ));
    }
    // The wind alone keeps the history: the frame after it is not a fresh one.
    let windy = || FrameData {
        time: 5.0,
        ..frame(0.6, 0.5)
    };
    if resets(r, &mut server, &steady, &windy) == 0 {
        return Err("look_change_resets_the_history: a wind change reset it".into());
    }
    Ok(())
}

pub(super) fn check_sun_turn_resets_the_history(r: &mut Renderer) -> Result<(), String> {
    let mut server = server_at(8200);
    let models = slab(&mut server);
    let frame = |elevation| frame_of(&models, sun(elevation), clouds_env(0.6), CloudQuality::High);
    let steady = || frame(40.0);
    // 5 degrees: reset. 1 degree: the history stays.
    let turned = resets(r, &mut server, &steady, &|| frame(45.0));
    let nudged = resets(r, &mut server, &steady, &|| frame(41.0));
    if turned != 0 || nudged == 0 {
        return Err(format!(
            "sun_turn_resets_the_history: 5 degrees {turned} differ (want 0), 1 degree {nudged} differ (want > 0)"
        ));
    }
    Ok(())
}

pub(super) fn check_cloud_type_changes_the_shape(r: &mut Renderer) -> Result<(), String> {
    let mut server = server_at(8300);
    let models = slab(&mut server);
    let mut image = |cloud_type| {
        let mut env = clouds_env(0.7);
        env.clouds.cloud_type = cloud_type;
        let frames: Vec<_> = (0..4)
            .map(|_| frame_of(&models, sun(40.0), env, CloudQuality::High))
            .collect();
        let mut target = fresh_target(r);
        render(r, &mut server, &mut target, &frames)
    };
    let stratus = image(0.0);
    let cumulus = image(1.0);
    let changed = differing(&stratus, &cumulus);
    if changed < 200 {
        return Err(format!(
            "cloud_type_changes_the_shape: only {changed} pixels differ"
        ));
    }
    Ok(())
}

/// The first frame of a history marches only the tile pattern (1 / 16 of the
/// pixels at High) and fills the rest from each tile's marched pixel: every
/// pixel of a tile equals the tile's corner, and no pixel is a hole.
pub(super) fn check_reset_frame_keeps_the_normal_cost(r: &mut Renderer) -> Result<(), String> {
    let mut server = server_at(8400);
    let frame = || frame_of(&[], sun(40.0), clouds_env(1.0), CloudQuality::High);
    let block = crate::clouds::cloud_params(CloudQuality::High)
        .expect("High runs clouds")
        .block as usize;
    let mut first_target = fresh_target(r);
    render(r, &mut server, &mut first_target, &[frame()]);
    let first = read_clouds(r, &first_target);
    let width = first_target
        .clouds
        .as_ref()
        .expect("a cloud view")
        .latest()
        .width() as usize;
    for (i, t) in first.iter().enumerate() {
        let (x, y) = (i % width, i / width);
        let corner = first[(y - y % block) * width + (x - x % block)];
        if *t != corner {
            return Err(format!(
                "reset_frame_keeps_the_normal_cost: texel ({x}, {y}) {t:?} was marched, its tile corner is {corner:?}"
            ));
        }
        if !t.iter().all(|c| c.is_finite()) {
            return Err(format!("reset_frame_keeps_the_normal_cost: texel {t:?}"));
        }
    }
    // No holes: as much sky is cloudy as after convergence.
    let mut steady_target = fresh_target(r);
    let frames: Vec<_> = (0..64).map(|_| frame()).collect();
    render(r, &mut server, &mut steady_target, &frames);
    let steady = read_clouds(r, &steady_target);
    let cloudy = |texels: &[[f32; 4]]| texels.iter().filter(|t| t[3] < 0.99).count();
    let (first_cloudy, steady_cloudy) = (cloudy(&first), cloudy(&steady));
    if steady_cloudy < first.len() / 4 || first_cloudy * 10 < steady_cloudy * 8 {
        return Err(format!(
            "reset_frame_keeps_the_normal_cost: {first_cloudy} cloudy texels on the reset frame, {steady_cloudy} converged"
        ));
    }
    Ok(())
}

pub(super) fn check_resize_resets_the_history(r: &mut Renderer) -> Result<(), String> {
    let mut server = server_at(7800);
    let models = slab(&mut server);
    let frame = || frame_of(&models, sun(40.0), clouds_env(0.6), CloudQuality::High);
    let mut old = fresh_target(r);
    let frames: Vec<_> = (0..5).map(|_| frame()).collect();
    render(r, &mut server, &mut old, &frames);
    // A resized viewport is a new target: it starts without history.
    let size = winit::dpi::PhysicalSize::new(TEST_SIZE + 32, TEST_SIZE + 32);
    let mut resized = r.create_viewport_target(size);
    let a = render(r, &mut server, &mut resized, &[frame()]);
    let mut fresh = r.create_viewport_target(size);
    let b = render(r, &mut server, &mut fresh, &[frame()]);
    let frames_run = resized.clouds.as_ref().map(CloudView::frames);
    if a != b || frames_run != Some(1) {
        return Err(format!(
            "resize_resets_the_history: {} pixels differ, frames {frames_run:?}",
            differing(&a, &b)
        ));
    }
    Ok(())
}

pub(super) fn check_switching_clouds_on_and_off_is_clean(r: &mut Renderer) -> Result<(), String> {
    let mut server = server_at(7900);
    let models = slab(&mut server);
    let scope = r.device().push_error_scope(wgpu::ErrorFilter::Validation);
    let mut target = fresh_target(r);
    let steps = [
        (CloudQuality::High, 0.5),
        (CloudQuality::High, 0.0),
        (CloudQuality::High, 0.5),
        (CloudQuality::Off, 0.5),
        (CloudQuality::High, 0.5),
        (CloudQuality::High, 0.5),
    ];
    for (quality, coverage) in steps {
        let frame = frame_of(&models, sun(40.0), clouds_env(coverage), quality);
        render(r, &mut server, &mut target, &[frame]);
    }
    if let Some(e) = pollster::block_on(scope.pop()) {
        return Err(format!("switching_clouds_on_and_off_is_clean: {e}"));
    }
    // Two frames since the last switch on: the history started afresh.
    let frames_run = target.clouds.as_ref().map(CloudView::frames);
    if frames_run != Some(2) {
        return Err(format!(
            "switching_clouds_on_and_off_is_clean: {frames_run:?} frames since switching on"
        ));
    }
    Ok(())
}

pub(super) fn check_geometry_skip_changes_nothing(r: &mut Renderer) -> Result<(), String> {
    let mut server = server_at(8000);
    let models = slab(&mut server);
    r.scene.clouds.block_override = Some(1);
    let env = |coverage| Environment {
        ao_strength: 1.0,
        ..clouds_env(coverage)
    };
    let mut image = |models: &[_], coverage, ao| {
        let mut frame = frame_of(models, sun(40.0), env(coverage), CloudQuality::High);
        frame.quality.ao = ao;
        let frames = [frame];
        let mut target = fresh_target(r);
        let pixels = render(r, &mut server, &mut target, &frames);
        let covered = if target.clouds.is_some() {
            read_clouds(r, &target)
                .iter()
                .filter(|t| t[3] == 1.0 && t[..3] == [0.0; 3])
                .count()
        } else {
            0
        };
        (pixels, covered)
    };
    // Sky pixels: where the slab leaves the clear sky as it is.
    let (empty, _) = image(&[], 0.0, false);
    let (slabbed, _) = image(&models, 0.0, false);
    let (with_ao, skipped) = image(&models, 1.0, true);
    let (without_ao, skipped_without) = image(&models, 1.0, false);
    let changed = (0..empty.len() / 4)
        .filter(|&i| empty[i * 4..i * 4 + 4] == slabbed[i * 4..i * 4 + 4])
        .filter(|&i| with_ao[i * 4..i * 4 + 4] != without_ao[i * 4..i * 4 + 4])
        .count();
    r.scene.clouds.block_override = None;
    if skipped <= skipped_without {
        return Err(format!(
            "geometry_skip_changes_nothing: the skip never ran ({skipped} vs {skipped_without} empty texels)"
        ));
    }
    if changed != 0 {
        return Err(format!(
            "geometry_skip_changes_nothing: {changed} sky pixels differ"
        ));
    }
    Ok(())
}
