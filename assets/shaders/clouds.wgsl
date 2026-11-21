// Volumetric clouds through a spherical shell above the camera (planet radius
// 6,360,000 m, centre straight below the world origin). The target is a
// half-resolution history: each frame one pixel per block x block tile is
// marched (Bayer order over frames, sub-pixel jitter per frame) and every
// other pixel is reprojected from last frame. Output: rgb = in-scattered
// radiance, a = transmittance; sky.wgsl composites it over the sky
// (sky * a + rgb). Lighting is read only through `cloud_light`; the march
// itself is `march_segment` (no screen, haze or history logic).

struct CameraUniform {
    view_proj: mat4x4f,
    inv_view_proj: mat4x4f,
    eye: vec3f,
};

struct LightUniform {
    // Direction TOWARD the light (world space, normalized on CPU).
    direction: vec3f,
    ambient: f32,
    color: vec3f,
    _pad: f32,
    sky_color: vec3f,
    _pad1: f32,
    ground_color: vec3f,
    _pad2: f32,
    light_view_proj: mat4x4f,
};

@group(0) @binding(0) var<uniform> camera: CameraUniform;
@group(0) @binding(1) var<uniform> light: LightUniform;

struct CloudUniform {
    // (ndc.xy, 1) -> world ray direction: the inverse of the rotation part of
    // view_proj (no eye position in it, so a far eye keeps precise rays).
    dir_from_ndc: mat4x4f,
    eye: vec3f,
    planet_radius: f32,
    // coverage, density, base altitude (m), thickness (m)
    settings: vec4f,
    // cloud type (0 stratus .. 1 cumulus), sub-pixel jitter (x, y) of this
    // frame in pixels (unused by the march), unused.
    look: vec4f,
    // Wind offset in metres (x, z), shape scale, frame index.
    wind: vec2f,
    scale: f32,
    frame: u32,
    // Size of the cloud target (= the view) in pixels.
    size: vec2f,
    steps: u32,
    light_steps: u32,
    // Last frame's camera, for reprojecting the history.
    prev_view_proj: mat4x4f,
    prev_eye: vec3f,
    history_valid: u32,
    // 1, 2, 4 or 8: a pixel marches once in block * block frames.
    block: u32,
    // 1 when the frame has a depth prepass to skip covered pixels with.
    has_depth: u32,
};

@group(1) @binding(0) var base_tex: texture_3d<f32>;
@group(1) @binding(1) var detail_tex: texture_3d<f32>;
@group(1) @binding(2) var weather_tex: texture_2d<f32>;
@group(1) @binding(3) var noise_sampler: sampler;
@group(1) @binding(4) var<uniform> u: CloudUniform;
// Last frame's result (rgb scatter, a transmittance) and the distance it
// represents per pixel (< 0: no data), and this frame's prepass depth.
@group(1) @binding(5) var prev_tex: texture_2d<f32>;
@group(1) @binding(6) var prev_dist: texture_2d<f32>;
@group(1) @binding(7) var depth_tex: texture_depth_2d;
@group(1) @binding(8) var history_sampler: sampler;

const PI: f32 = 3.14159265;
// Distance value of a pixel a fresh history has not marched yet.
const NO_DATA: f32 = -2.0;
// Noise tile edges in metres at scale 1 (the weather period is what
// `wind_offset` wraps by; the others divide it).
const WEATHER_TILE: f32 = 32768.0;
const BASE_TILE: f32 = 1024.0;
const DETAIL_TILE: f32 = 256.0;
// Extinction per metre at density 1.
const EXTINCTION: f32 = 0.012;
// Longest stretch of the shell one ray marches.
const MAX_MARCH: f32 = 24000.0;
// Clouds fade into the sky between these distances; past the end they are gone.
const HAZE_START: f32 = 18000.0;
const HAZE_END: f32 = 80000.0;
// Smallest share of a marched pixel's result in its history: the pixel's n-th
// march since a reset weighs 1 / n (a running mean of its jittered samples,
// so a still sky converges fast and then stops shimmering), down to this.
const HISTORY_BLEND: f32 = 0.15;

struct CloudLight {
    sun_dir: vec3f,
    sun_radiance: vec3f,
    ambient_top: vec3f,
    ambient_bottom: vec3f,
};

// The only place the march reads lighting. Sun and sky colours are the same
// everywhere in the shell, so `march_segment` calls it once per segment (at
// its origin), not per sample: a per-sample read would cost a uniform load
// and a normalize for nothing. A physical sky replaces this one function and
// may use `world_pos`.
fn cloud_light(world_pos: vec3f) -> CloudLight {
    var l: CloudLight;
    let len = max(length(light.direction), 1e-4);
    l.sun_dir = light.direction / len;
    // The planet's shadow: the sun fades out as it sets.
    let sun_up = smoothstep(-0.06, 0.02, l.sun_dir.y);
    // As the mesh shader: a white wall facing the sun shows (1 - ambient) * color.
    l.sun_radiance = 1.8 * PI * (1.0 - light.ambient) * light.color * sun_up;
    // The sky light of a low sun is mostly its own colour scattered: tint the
    // ambient toward it so shaded cloud bodies read orange-brown, not grey.
    let tint = mix(vec3f(1.0), light.color / max(max(light.color.r, light.color.g), max(light.color.b, 1e-3)), 0.25 * sun_up);
    l.ambient_top = 3.5 * light.ambient * light.sky_color * tint;
    l.ambient_bottom = 2.4 * light.ambient * light.ground_color * tint;
    return l;
}

fn remap(v: f32, lo: f32, hi: f32, nlo: f32, nhi: f32) -> f32 {
    return nlo + (v - lo) / max(hi - lo, 1e-4) * (nhi - nlo);
}

// Height above the cloud layer's base as a share of its thickness; stable
// where the sphere's 6.36e6 m radius would eat f32 precision.
fn height_fraction(p: vec3f) -> f32 {
    let r = u.planet_radius;
    let num = 2.0 * r * p.y + dot(p, p);
    let h = num / (sqrt(max(r * r + num, 1.0)) + r);
    return (h - u.settings.z) / u.settings.w;
}

// `fine` in [0, 1] fades the fine octaves to their mean: a sample that stands
// for a long stretch (a march step, a light march step) cannot resolve them,
// and sampling them anyway only adds noise.
fn density(p: vec3f, hf: f32, detail: f32, fine: f32) -> f32 {
    let coverage = u.settings.x;
    let wp = p.xz - u.wind;
    // A slow warp (whole waves per weather tile, so it wraps with the wind)
    // bends the weather's straight lattice lines; the tile itself is 32 km,
    // so little of it repeats within the 24 km march range.
    let k = 6.2831853 / (WEATHER_TILE * u.scale);
    let warp = 100.0 * u.scale * vec2f(sin(wp.y * k * 13.0), sin(wp.x * k * 11.0));
    let weather = textureSampleLevel(weather_tex, noise_sampler, (wp + warp) / (WEATHER_TILE * u.scale), 0.0);
    let threshold = 0.95 - 0.95 * coverage;
    let cov = smoothstep(threshold, threshold + 0.25, weather.r);
    if (cov <= 0.0) {
        return 0.0;
    }
    // Vertical profile by cloud type: 0 = flat stratus sheet (one height
    // everywhere), 1 = towering cumulus; taller where the weather map is
    // heavy and shallower toward its edges, so blobs have no vertical walls.
    // Each weather cell shifts the type and height (B, A), so no two clouds
    // share a silhouette.
    let ctype = clamp(u.look.x + (weather.b - 0.5) * 0.4, 0.0, 1.0);
    let var_h = mix(0.5, weather.g, clamp(ctype * 2.0, 0.0, 1.0));
    let top = clamp(mix(0.45, 1.0, var_h) * mix(0.4, 1.0, cov) * mix(0.45, 1.1, ctype) * mix(0.8, 1.15, weather.a), 0.1, 0.85);
    // Toward the horizon the layer thins out into a deck of small low cloudlets.
    let far = smoothstep(6000.0, 16000.0, distance(p, u.eye));
    let top_far = top * mix(1.0, 0.4, far);
    let grad = smoothstep(0.0, 0.12, hf) * (1.0 - smoothstep(top_far * 0.6, top_far, hf));
    if (grad <= 0.0) {
        return 0.0;
    }
    let tile = BASE_TILE * u.scale;
    // The base noise tile is 1 km: offset it per weather cell so its repeats
    // do not line up.
    let boff = vec2f(weather.a, weather.b) * 5.0;
    let b = textureSampleLevel(base_tex, noise_sampler, vec3f(wp.x / tile + boff.x, hf * u.settings.w / tile, wp.y / tile + boff.y), 0.0);
    // Far away a pixel spans more than the fine octaves: fade them to their
    // mean so they do not alias.
    let lod = fine * (1.0 - smoothstep(1500.0, 7000.0, distance(p, u.eye)));
    // The noise carves the shape: the height profile only scales it, so the
    // top breaks into lobes and the base stays flatter.
    let n0 = mix(b.r * 0.7 + b.g * 0.3, b.r * 0.6 + b.g * 0.28 + b.b * 0.12, lod);
    let thr = mix(0.55, 0.3, cov);
    let n = clamp((n0 - 0.3) * 1.6, 0.0, 1.0);
    var s = n * grad;
    // Erosion only where the base is near the cloud's edge (deep inside and
    // in clear air the detail would change nothing): the detail pushes the
    // threshold around, so the edge breaks into small billows.
    if (detail > 0.0 && s > thr - 0.1 && s < thr + 0.35) {
        let dt = DETAIL_TILE * u.scale;
        let q = vec3f(wp.x / dt, hf * u.settings.w / dt, wp.y / dt) + (b.gba - 0.4) * 0.2;
        let d = textureSampleLevel(detail_tex, noise_sampler, q, 0.0);
        let fbm = d.r * 0.7 + d.g * 0.3;
        // Wispy at the base, billowy at the top.
        let erode = mix(fbm, 1.0 - fbm, clamp(hf * 3.0, 0.0, 1.0));
        s -= (erode - 0.3) * 0.32 * detail * lod;
    }
    let shape = clamp(remap(s, thr, thr + 0.25, 0.0, 1.0), 0.0, 1.0);
    // Weather fringes fade in: a sliver of coverage must not give a small hard-edged block.
    return shape * smoothstep(0.0, 0.25, cov) * u.settings.y;
}

fn hg(cos_t: f32, g: f32) -> f32 {
    let g2 = g * g;
    return (1.0 - g2) / (4.0 * PI * pow(max(1.0 + g2 - 2.0 * g * cos_t, 1e-3), 1.5));
}

// Dual lobe: strong forward (silver lining), weak back.
fn phase(cos_t: f32, k: f32) -> f32 {
    return mix(hg(cos_t, 0.8 * k), hg(cos_t, -0.3 * k), 0.3);
}

// The three multiple-scattering phase weights of a ray (octave n scatters
// 0.5^n as wide with 0.5^n of the energy); constant along the ray.
fn phase_octaves(cos_t: f32) -> vec3f {
    return vec3f(phase(cos_t, 1.0), 0.4 * phase(cos_t, 0.5), 0.2 * phase(cos_t, 0.25));
}

// Sun light reaching a sample with optical depth `od` toward the sun: Beer
// with three octaves of multiple scattering (each octave extinguishes 0.3x
// as much).
fn sun_scatter(od: f32, ph: vec3f) -> f32 {
    return ph.x * (exp(-od) + 1.2 * exp(-od * 4.0)) + ph.y * exp(-od * 0.4) + ph.z * exp(-od * 0.15);
}

// Optical depth from `p` toward the sun: short geometric steps, the last
// sample far.
fn light_optical_depth(p: vec3f, sun_dir: vec3f) -> f32 {
    var od = 0.0;
    var t = 0.0;
    var step_len = 60.0;
    for (var i = 0u; i < u.light_steps; i++) {
        var len = step_len;
        if (i + 1u == u.light_steps) {
            len = 2500.0;
        }
        let q = p + sun_dir * (t + len * 0.5);
        let hf = height_fraction(q);
        if (hf > 0.0 && hf < 1.0) {
            od += density(q, hf, 0.0, 0.0) * EXTINCTION * len;
        }
        t += len;
        step_len *= 1.9;
    }
    return od;
}

// Near and far hits of the ray with a sphere around the planet's centre, from
// b = dot(c, d) and c2r = |c|^2 - r^2 (computed without the huge terms).
// x = -1 when it misses.
fn sphere_hit(b: f32, c2r: f32) -> vec2f {
    let disc = b * b - c2r;
    if (disc < 0.0) {
        return vec2f(-1.0);
    }
    let s = sqrt(disc);
    return vec2f(-b - s, -b + s);
}

// Interval of the ray inside the shell; y <= x means none.
fn shell_interval(ro: vec3f, rd: vec3f) -> vec2f {
    let big_r = u.planet_radius;
    let alt = u.settings.z;
    let top = alt + u.settings.w;
    // |c|^2 - R^2 with c = ro + (0, R, 0).
    let c2 = 2.0 * big_r * ro.y + dot(ro, ro);
    let b = big_r * rd.y + dot(ro, rd);
    let c2_inner = c2 - 2.0 * big_r * alt - alt * alt;
    let c2_outer = c2 - 2.0 * big_r * top - top * top;
    let planet = sphere_hit(b, c2);
    let inner = sphere_hit(b, c2_inner);
    let outer = sphere_hit(b, c2_outer);
    var enter = 0.0;
    var leave = 0.0;
    if (c2_inner < 0.0) {
        // Below the layer: look up through its base.
        enter = inner.y;
        leave = outer.y;
    } else if (c2_outer < 0.0) {
        // Inside it.
        enter = 0.0;
        leave = outer.y;
        if (inner.x > 0.0) {
            leave = inner.x;
        }
    } else {
        // Above it.
        if (outer.x < 0.0 && outer.y < 0.0) {
            return vec2f(0.0);
        }
        enter = max(outer.x, 0.0);
        leave = outer.y;
        if (inner.x > 0.0) {
            leave = inner.x;
        }
    }
    // The ground ends the ray.
    if (planet.x > 0.0) {
        leave = min(leave, planet.x);
    }
    return vec2f(enter, leave);
}

// White per-pixel hash in [0, 1) (interleaved gradient noise left visible
// bands), moved by the golden ratio every time the pixel marches so its
// successive samples are spread out.
fn pcg(v: u32) -> u32 {
    let state = v * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

fn pixel_jitter(px: vec2u) -> f32 {
    let h = pcg(px.x + pcg(px.y + 0x9e3779b9u));
    let turn = u.frame / (u.block * u.block);
    return fract(f32(h >> 8u) / 16777216.0 + f32(turn) * 0.6180339);
}

struct VsOut {
    @builtin(position) clip_pos: vec4f,
};

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> VsOut {
    let ndc = vec2f(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0;
    var out: VsOut;
    out.clip_pos = vec4f(ndc, 0.0, 1.0);
    return out;
}

struct Marched {
    // rgb scattered radiance, a transmittance.
    color: vec4f,
    // Transmittance-weighted mean distance of the cloud the ray met (the
    // middle of the segment when it met none).
    dist: f32,
};

// Marches the ray from `t_min` to `t_max` through the shell: (scatter,
// transmittance) and the mean cloud distance. No screen, haze or history
// logic: a depth-limited march, cloud shadows (a ground point toward the sun)
// or a probe's march are the same call. `jitter` in [0, 1) offsets the sample
// positions within their steps.
fn march_segment_dist(ro: vec3f, rd: vec3f, t_min: f32, t_max: f32, jitter: f32) -> Marched {
    var out: Marched;
    let len = t_max - t_min;
    out.color = vec4f(0.0, 0.0, 0.0, 1.0);
    out.dist = t_min + len * 0.5;
    if (len <= 0.0) {
        return out;
    }
    let l = cloud_light(ro);
    // Below the horizon or in the planet's shadow the sun adds nothing: no
    // light march, no phase.
    let lit = any(l.sun_radiance > vec3f(0.0));
    let cos_t = dot(rd, l.sun_dir);
    let ph = phase_octaves(cos_t);
    let powder_mix = 0.5 * (1.0 - clamp(cos_t, 0.0, 1.0));
    // Coarse steps (growing from 0.5x to 1.5x the mean, which is len / steps)
    // cross empty space; the first dense sample backs up half a coarse step
    // and from there on fine steps (sized so a sample absorbs about 0.4,
    // never longer than a coarse one) integrate the cloud until three empty
    // samples in a row. The light march is redone every 90 m only.
    let dt_mean = len / f32(max(u.steps, 1u));
    var t = t_min + jitter * dt_mean * 0.5;
    var fine = false;
    var fine_dt = 8.0;
    var empty_run = 0u;
    var od_sun = 0.0;
    var t_light = -1.0e9;
    var trans = 1.0;
    var radiance = vec3f(0.0);
    var dist_sum = 0.0;
    var weight_sum = 0.0;
    for (var k = 0u; k < u.steps + u.steps / 2u; k++) {
        if (trans < 0.03 || t >= t_max) {
            break;
        }
        let dt_coarse = dt_mean * mix(0.5, 1.5, (t - t_min) / len);
        let dt = select(dt_coarse, min(fine_dt, dt_coarse), fine);
        let p = ro + rd * t;
        let hf = height_fraction(p);
        var d = 0.0;
        if (hf > 0.0 && hf < 1.0) {
            d = density(p, hf, 1.0, 1.0 - smoothstep(100.0, 300.0, dt));
        }
        if (!fine) {
            if (d >= 0.002) {
                fine = true;
                empty_run = 0u;
                t = max(t - dt_coarse * 0.5, t_min);
            } else {
                t += dt_coarse;
            }
            continue;
        }
        if (d < 0.002) {
            empty_run += 1u;
            if (empty_run >= 3u) {
                fine = false;
            }
            t += dt;
            continue;
        }
        empty_run = 0u;
        let od = d * EXTINCTION * dt;
        var sun = vec3f(0.0);
        if (lit) {
            if (t - t_light > 300.0) {
                od_sun = light_optical_depth(p, l.sun_dir);
                t_light = t;
            }
            // Powder darkens thin sun-facing edges, mostly when looking away from the sun.
            let powder = mix(0.45, 1.0, 1.0 - exp(-od_sun * 2.0));
            sun = l.sun_radiance * sun_scatter(od_sun, ph) * mix(1.0, powder, powder_mix);
        }
        let ambient = mix(l.ambient_bottom, l.ambient_top, clamp(hf, 0.0, 1.0)) * mix(0.35, 1.0, clamp(hf, 0.0, 1.0));
        let absorbed = 1.0 - exp(-od);
        radiance += trans * absorbed * (sun + ambient);
        dist_sum += t * trans * absorbed;
        weight_sum += trans * absorbed;
        trans *= 1.0 - absorbed;
        fine_dt = clamp(1.0 / (d * EXTINCTION), 12.0, select(480.0, 160.0, u.steps >= 32u));
        t += dt;
    }
    out.color = vec4f(min(radiance, vec3f(60000.0)), clamp(trans, 0.0, 1.0));
    if (weight_sum > 0.01) {
        out.dist = dist_sum / weight_sum;
    }
    return out;
}

fn march_segment(ro: vec3f, rd: vec3f, t_min: f32, t_max: f32, jitter: f32) -> vec4f {
    return march_segment_dist(ro, rd, t_min, t_max, jitter).color;
}

// What the camera sees along `rd`: the shell interval, the march and the
// distance haze. Far clouds melt into the sky colour of their direction.
fn march_sky(ro: vec3f, rd: vec3f, jitter: f32) -> Marched {
    var out: Marched;
    out.color = vec4f(0.0, 0.0, 0.0, 1.0);
    // No cloud: the history reprojects as if it sat far away.
    out.dist = 100000.0;
    let span = shell_interval(ro, rd);
    let t0 = span.x;
    let len = min(span.y - span.x, MAX_MARCH);
    // Past the haze end the result would fade to nothing anyway.
    if (len <= 0.0 || t0 >= HAZE_END) {
        return out;
    }
    out = march_segment_dist(ro, rd, t0, t0 + len, jitter);
    let haze = smoothstep(HAZE_START, HAZE_END, t0);
    out.color = vec4f(out.color.rgb * (1.0 - haze), mix(out.color.a, 1.0, haze));
    return out;
}

fn bayer2(p: vec2u) -> u32 {
    let a = p.x & 1u;
    let b = p.y & 1u;
    return 2u * (a ^ b) + b;
}

// Position of a pixel in the update order of a block x block tile (block a
// power of two). Consecutive slots are far apart on screen.
fn update_slot(px: vec2u, block: u32) -> u32 {
    let levels = firstTrailingBit(block);
    var slot = 0u;
    var weight = 1u;
    for (var j = 0u; j < levels; j++) {
        slot += weight * bayer2(px >> vec2u(levels - 1u - j));
        weight *= 4u;
    }
    return slot;
}

// Whether the prepass saw geometry over this pixel and the ones around it
// (the sky's bilinear upsample and the history's taps reach one pixel away):
// the sky shows none of it. The depth is `r` times the size of this target.
fn covered(px: vec2i) -> bool {
    let dims = vec2f(textureDimensions(depth_tex));
    let r = max(i32(round(dims.x / u.size.x)), 1);
    // 2 x 2 gathers over the 3 r x 3 r depth pixels of the 3 x 3 neighbourhood.
    let n = (3 * r + 1) / 2;
    let base = vec2f(px * r - vec2i(r) + vec2i(1));
    for (var y = 0; y < n; y++) {
        for (var x = 0; x < n; x++) {
            let uv = (base + vec2f(f32(x), f32(y)) * 2.0) / dims;
            if (any(textureGather(depth_tex, history_sampler, uv) >= vec4f(1.0))) {
                return false;
            }
        }
    }
    return true;
}

// Catmull-Rom resample of the history in 5 bilinear taps: a plain bilinear
// read blurs a little more every frame a pixel is only reprojected.
fn sample_history(uv: vec2f) -> vec4f {
    let dims = u.size;
    let pos = uv * dims;
    let c = floor(pos - 0.5) + 0.5;
    let f = pos - c;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let w12 = w1 + w2;
    let t0 = (c - 1.0) / dims;
    let t12 = (c + w2 / w12) / dims;
    let t3 = (c + 2.0) / dims;
    var sum = textureSampleLevel(prev_tex, history_sampler, vec2f(t12.x, t0.y), 0.0) * (w12.x * w0.y)
        + textureSampleLevel(prev_tex, history_sampler, vec2f(t0.x, t12.y), 0.0) * (w0.x * w12.y)
        + textureSampleLevel(prev_tex, history_sampler, t12, 0.0) * (w12.x * w12.y)
        + textureSampleLevel(prev_tex, history_sampler, vec2f(t3.x, t12.y), 0.0) * (w3.x * w12.y)
        + textureSampleLevel(prev_tex, history_sampler, vec2f(t12.x, t3.y), 0.0) * (w12.x * w3.y);
    // The four corner taps are dropped: renormalise.
    sum = max(sum / (w12.x * w0.y + w0.x * w12.y + w12.x * w12.y + w3.x * w12.y + w12.x * w3.y), vec4f(0.0));
    return vec4f(sum.rgb, min(sum.a, 1.0));
}

// A fresh march result limited to the range of the history around where the
// pixel was last frame (3 x 3 texels, TAA's neighbourhood clamp, in the
// history's own space): the one marched pixel among a block of reprojected
// ones cannot pop out of its surroundings.
fn clamp_to_history(m: vec4f, uv: vec2f) -> vec4f {
    let centre = vec2i(uv * u.size);
    let hi_corner = vec2i(u.size) - vec2i(1);
    var lo = vec4f(1.0e9);
    var hi = vec4f(-1.0e9);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let h = textureLoad(prev_tex, clamp(centre + vec2i(x, y), vec2i(0), hi_corner), 0);
            lo = min(lo, h);
            hi = max(hi, h);
        }
    }
    return clamp(m, lo, hi);
}

fn ray_dir(pix: vec2f) -> vec3f {
    let ndc = vec2f(pix.x / u.size.x * 2.0 - 1.0, 1.0 - pix.y / u.size.y * 2.0);
    return normalize((u.dir_from_ndc * vec4f(ndc, 1.0, 0.0)).xyz);
}

struct FsOut {
    @location(0) color: vec4f,
    @location(1) dist: f32,
};

@fragment
fn fs_march(in: VsOut) -> FsOut {
    var out: FsOut;
    let px = vec2i(in.clip_pos.xy);
    let rd = ray_dir(in.clip_pos.xy);
    // Looking down from under the layer: nothing to see, nothing to keep.
    if (rd.y <= 0.0 && u.eye.y < u.settings.z) {
        out.color = vec4f(0.0, 0.0, 0.0, 1.0);
        out.dist = 100000.0;
        return out;
    }

    // Where the point this pixel showed last frame was on screen.
    var have = false;
    var history = vec4f(0.0, 0.0, 0.0, 1.0);
    var prev_uv = vec2f(0.0);
    var dist = 0.0;
    if (u.history_valid != 0u) {
        dist = textureLoad(prev_dist, px, 0).r;
        let clip = u.prev_view_proj * vec4f(u.eye + rd * dist, 1.0);
        if (dist >= 0.0 && clip.w > 0.0) {
            let puv = clip.xy / clip.w * vec2f(0.5, -0.5) + 0.5;
            if (all(puv >= vec2f(0.0)) && all(puv < vec2f(1.0))) {
                history = sample_history(puv);
                prev_uv = puv;
                have = true;
            }
        }
    }
    let turn = update_slot(vec2u(px), u.block) == u.frame % (u.block * u.block);
    if (u.history_valid == 0u && !turn) {
        // A fresh history marches the normal tile pattern only; `fs_fill`
        // fills the rest from each tile's marched pixel.
        out.color = vec4f(0.0, 0.0, 0.0, 1.0);
        out.dist = NO_DATA;
        return out;
    }
    if (have && !turn) {
        out.color = history;
        out.dist = dist;
        return out;
    }
    if (u.has_depth != 0u && covered(px)) {
        out.color = vec4f(0.0, 0.0, 0.0, 1.0);
        out.dist = -1.0;
        return out;
    }
    // The marched ray goes through this frame's jittered point of the pixel.
    let m = march_sky(u.eye, ray_dir(in.clip_pos.xy), pixel_jitter(vec2u(px)));
    // A pixel's first turn since a reset replaces its filled-in value.
    let blend = have && u.frame >= u.block * u.block;
    var fresh = m.color;
    if (blend) {
        fresh = clamp_to_history(fresh, prev_uv);
    }
    out.color = select(m.color, mix(history, fresh, max(1.0 / f32(u.frame / (u.block * u.block) + 1u), HISTORY_BLEND)), blend);
    out.dist = m.dist;
    return out;
}

// Runs once after the first march of a fresh history (reads that march's
// output as prev_tex / prev_dist): every pixel without data takes the value of
// the pixel its block x block tile marched (the one at the tile's corner is
// slot 0, which is the frame-0 turn). The image is blocky until the pixels
// have had their own turn.
@fragment
fn fs_fill(in: VsOut) -> FsOut {
    var out: FsOut;
    var px = vec2i(in.clip_pos.xy);
    var dist = textureLoad(prev_dist, px, 0).r;
    if (dist == NO_DATA) {
        px = px - px % vec2i(i32(u.block));
        dist = textureLoad(prev_dist, px, 0).r;
    }
    if (dist < 0.0) {
        // The tile's pixel saw geometry: nothing to copy.
        out.color = vec4f(0.0, 0.0, 0.0, 1.0);
        out.dist = -1.0;
        return out;
    }
    out.color = textureLoad(prev_tex, px, 0);
    out.dist = dist;
    return out;
}
