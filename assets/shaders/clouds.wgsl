// Volumetric clouds: one raymarch per texel of a quarter-resolution target
// through a spherical shell above the camera (planet radius 6,360,000 m,
// centre straight below the world origin). Output: rgb = in-scattered
// radiance, a = transmittance; sky.wgsl composites it over the sky
// (sky * a + rgb). Lighting is read only through `cloud_light`.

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
    inv_view_proj: mat4x4f,
    eye: vec3f,
    planet_radius: f32,
    // coverage, density, base altitude (m), thickness (m)
    settings: vec4f,
    // Wind offset in metres (x, z), shape scale, frame index.
    wind: vec2f,
    scale: f32,
    frame: u32,
    // Size of the cloud target in texels.
    size: vec2f,
    steps: u32,
    light_steps: u32,
};

@group(1) @binding(0) var base_tex: texture_3d<f32>;
@group(1) @binding(1) var detail_tex: texture_3d<f32>;
@group(1) @binding(2) var weather_tex: texture_2d<f32>;
@group(1) @binding(3) var noise_sampler: sampler;
@group(1) @binding(4) var<uniform> u: CloudUniform;

const PI: f32 = 3.14159265;
// Noise tile edges in metres at scale 1 (the weather period is what
// `wind_offset` wraps by; the others divide it).
const WEATHER_TILE: f32 = 16384.0;
const BASE_TILE: f32 = 4096.0;
const DETAIL_TILE: f32 = 512.0;
// Extinction per metre at density 1.
const EXTINCTION: f32 = 0.03;
// Longest stretch of the shell one ray marches.
const MAX_MARCH: f32 = 45000.0;

struct CloudLight {
    sun_dir: vec3f,
    sun_radiance: vec3f,
    ambient_top: vec3f,
    ambient_bottom: vec3f,
};

// The only place the march reads lighting.
fn cloud_light(world_pos: vec3f) -> CloudLight {
    var l: CloudLight;
    let len = max(length(light.direction), 1e-4);
    l.sun_dir = light.direction / len;
    // The planet's shadow: the sun fades out as it sets.
    let sun_up = smoothstep(-0.06, 0.02, l.sun_dir.y);
    l.sun_radiance = PI * light.color * sun_up;
    l.ambient_top = light.ambient * light.sky_color;
    l.ambient_bottom = light.ambient * light.ground_color;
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

fn density(p: vec3f, hf: f32, detail: bool) -> f32 {
    let coverage = u.settings.x;
    let wp = p.xz - u.wind;
    let weather = textureSampleLevel(weather_tex, noise_sampler, wp / (WEATHER_TILE * u.scale), 0.0);
    let threshold = 0.95 - 0.95 * coverage;
    let cov = smoothstep(threshold, threshold + 0.25, weather.r);
    if (cov <= 0.0) {
        return 0.0;
    }
    // Rounded bottom, thinner top; taller where the weather says so.
    let top = mix(0.45, 1.0, weather.g);
    let grad = smoothstep(0.0, 0.12, hf) * (1.0 - smoothstep(top * 0.6, top, hf));
    if (grad <= 0.0) {
        return 0.0;
    }
    let tile = BASE_TILE * u.scale;
    let b = textureSampleLevel(base_tex, noise_sampler, vec3f(wp.x / tile, hf * u.settings.w / tile, wp.y / tile), 0.0);
    let low = b.g * 0.625 + b.b * 0.25 + b.a * 0.125;
    var shape = clamp(remap(b.r, -(1.0 - low), 1.0, 0.0, 1.0), 0.0, 1.0) * grad;
    // Fuller where the weather says so; thin fringes elsewhere.
    shape = clamp(remap(shape, mix(0.75, 0.2, cov), 1.0, 0.0, 1.0), 0.0, 1.0);
    if (detail && shape > 0.0) {
        let dt = DETAIL_TILE * u.scale;
        let d = textureSampleLevel(detail_tex, noise_sampler, vec3f(wp.x / dt, hf * u.settings.w / dt, wp.y / dt), 0.0);
        let fbm = d.r * 0.625 + d.g * 0.25 + d.b * 0.125;
        // Wispy at the base, billowy at the top.
        let erode = mix(fbm, 1.0 - fbm, clamp(hf * 3.0, 0.0, 1.0));
        shape = clamp(remap(shape, erode * 0.35, 1.0, 0.0, 1.0), 0.0, 1.0);
    }
    return shape * u.settings.y;
}

fn hg(cos_t: f32, g: f32) -> f32 {
    let g2 = g * g;
    return (1.0 - g2) / (4.0 * PI * pow(max(1.0 + g2 - 2.0 * g * cos_t, 1e-3), 1.5));
}

// Dual lobe: strong forward (silver lining), weak back.
fn phase(cos_t: f32, k: f32) -> f32 {
    return mix(hg(cos_t, 0.8 * k), hg(cos_t, -0.3 * k), 0.3);
}

// Sun light reaching a sample with optical depth `od` toward the sun: Beer
// with three octaves of multiple scattering (each octave scatters wider and
// extinguishes less).
fn sun_scatter(od: f32, cos_t: f32) -> f32 {
    var sum = 0.0;
    var a = 1.0;
    var b = 1.0;
    var c = 1.0;
    for (var n = 0; n < 3; n++) {
        sum += a * phase(cos_t, b) * exp(-od * c);
        a *= 0.5;
        b *= 0.5;
        c *= 0.5;
    }
    return sum;
}

// Optical depth from `p` toward the sun: short geometric steps, the last
// sample far.
fn light_optical_depth(p: vec3f, sun_dir: vec3f) -> f32 {
    var od = 0.0;
    var t = 0.0;
    for (var i = 0u; i < u.light_steps; i++) {
        var len = 60.0 * pow(1.9, f32(i));
        if (i + 1u == u.light_steps) {
            len = 2500.0;
        }
        let q = p + sun_dir * (t + len * 0.5);
        let hf = height_fraction(q);
        if (hf > 0.0 && hf < 1.0) {
            od += density(q, hf, false) * EXTINCTION * len;
        }
        t += len;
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

fn ign(px: vec2f) -> f32 {
    return fract(52.9829189 * fract(dot(px, vec2f(0.06711056, 0.00583715))));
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

@fragment
fn fs_march(in: VsOut) -> @location(0) vec4f {
    let uv = in.clip_pos.xy / u.size;
    let ndc = vec2f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let near = u.inv_view_proj * vec4f(ndc, 0.0, 1.0);
    let mid = u.inv_view_proj * vec4f(ndc, 0.5, 1.0);
    let rd = normalize(mid.xyz / mid.w - near.xyz / near.w);
    let ro = u.eye;

    let span = shell_interval(ro, rd);
    let t0 = span.x;
    let len = min(span.y - span.x, MAX_MARCH);
    if (len <= 0.0 || (rd.y <= 0.0 && ro.y < u.settings.z)) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }

    let l = cloud_light(ro);
    let cos_t = dot(rd, l.sun_dir);
    let steps = max(u.steps, 1u);
    let dt = len / f32(steps);
    var t = t0 + dt * ign(in.clip_pos.xy + 5.588238 * f32(u.frame % 64u));
    var trans = 1.0;
    var radiance = vec3f(0.0);
    let end = t0 + len;
    for (var i = 0u; i < steps; i++) {
        if (trans < 0.01 || t > end) {
            break;
        }
        let p = ro + rd * t;
        let hf = height_fraction(p);
        let d = select(0.0, density(p, hf, true), hf > 0.0 && hf < 1.0);
        if (d < 0.002) {
            // Empty space: step on faster.
            t += dt * 2.0;
            continue;
        }
        let od = d * EXTINCTION * dt;
        let od_sun = light_optical_depth(p, l.sun_dir);
        // Powder darkens thin sun-facing edges, mostly when looking away from the sun.
        let powder = 1.0 - exp(-od_sun * 2.0);
        let sun = l.sun_radiance * sun_scatter(od_sun, cos_t) * mix(1.0, powder, 0.5 * (1.0 - clamp(cos_t, 0.0, 1.0)));
        let ambient = mix(l.ambient_bottom, l.ambient_top, clamp(hf, 0.0, 1.0)) * mix(0.35, 1.0, clamp(hf, 0.0, 1.0));
        let absorbed = 1.0 - exp(-od);
        radiance += trans * absorbed * (sun + ambient);
        trans *= 1.0 - absorbed;
        t += dt;
    }

    // Far clouds melt into the sky colour of their direction.
    let haze = smoothstep(40000.0, 140000.0, t0);
    radiance *= 1.0 - haze;
    trans = mix(trans, 1.0, haze);
    return vec4f(min(radiance, vec3f(60000.0)), clamp(trans, 0.0, 1.0));
}
