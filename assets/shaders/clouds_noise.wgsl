// Tileable noise for the volumetric clouds, generated once on the GPU
// (clouds.rs `Clouds::build_noise`). Every lattice wraps with its period, so
// the textures repeat seamlessly (the wind scrolls them).
//   base    128^3: R perlin-worley, G B A inverted worley at 3 frequencies
//   detail   32^3: R G B inverted worley at 3 frequencies
//   weather 1024^2 (one tile = 32 km): R coverage fbm, G cloud height
//   variation, B cloud type variation, A shape offset

@group(0) @binding(0) var out3: texture_storage_3d<rgba8unorm, write>;
@group(0) @binding(1) var out2: texture_storage_2d<rgba8unorm, write>;

fn pcg3d(v_in: vec3u) -> vec3u {
    var v = v_in * 1664525u + 1013904223u;
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v ^= v >> vec3u(16u);
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    return v;
}

// Uniform random in [0, 1)^3 for a lattice cell, wrapped by `period`.
fn rand3(cell: vec3i, period: i32, seed: u32) -> vec3f {
    let w = vec3u(((cell % period) + period) % period) + vec3u(seed * 7919u);
    return vec3f(pcg3d(w) >> vec3u(8u)) * (1.0 / 16777216.0);
}

// Inverted worley (1 at a feature point), `period` cells across the unit cube.
fn worley3(uvw: vec3f, period: i32, seed: u32) -> f32 {
    let x = uvw * f32(period);
    let cell = vec3i(floor(x));
    let f = fract(x);
    var d = 1.0;
    for (var k = -1; k <= 1; k++) {
        for (var j = -1; j <= 1; j++) {
            for (var i = -1; i <= 1; i++) {
                let o = vec3i(i, j, k);
                let p = vec3f(o) + rand3(cell + o, period, seed);
                d = min(d, distance(f, p));
            }
        }
    }
    return 1.0 - clamp(d, 0.0, 1.0);
}

fn quintic(t: vec3f) -> vec3f {
    return t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
}

fn grad3(cell: vec3i, period: i32, seed: u32, f: vec3f) -> f32 {
    return dot(rand3(cell, period, seed) * 2.0 - 1.0, f);
}

// Gradient noise in about [-1, 1], `period` cells across the unit cube.
fn perlin3(uvw: vec3f, period: i32, seed: u32) -> f32 {
    let x = uvw * f32(period);
    let c = vec3i(floor(x));
    let f = fract(x);
    let u = quintic(f);
    let n000 = grad3(c + vec3i(0, 0, 0), period, seed, f - vec3f(0.0, 0.0, 0.0));
    let n100 = grad3(c + vec3i(1, 0, 0), period, seed, f - vec3f(1.0, 0.0, 0.0));
    let n010 = grad3(c + vec3i(0, 1, 0), period, seed, f - vec3f(0.0, 1.0, 0.0));
    let n110 = grad3(c + vec3i(1, 1, 0), period, seed, f - vec3f(1.0, 1.0, 0.0));
    let n001 = grad3(c + vec3i(0, 0, 1), period, seed, f - vec3f(0.0, 0.0, 1.0));
    let n101 = grad3(c + vec3i(1, 0, 1), period, seed, f - vec3f(1.0, 0.0, 1.0));
    let n011 = grad3(c + vec3i(0, 1, 1), period, seed, f - vec3f(0.0, 1.0, 1.0));
    let n111 = grad3(c + vec3i(1, 1, 1), period, seed, f - vec3f(1.0, 1.0, 1.0));
    let x00 = mix(n000, n100, u.x);
    let x10 = mix(n010, n110, u.x);
    let x01 = mix(n001, n101, u.x);
    let x11 = mix(n011, n111, u.x);
    return mix(mix(x00, x10, u.y), mix(x01, x11, u.y), u.z) * 1.6;
}

// The 2D noises use the z = 0.5 slice of the 3D lattice; the third axis of
// the lattice wraps too, so they tile in x and y.
fn perlin2(uv: vec2f, period: i32, seed: u32) -> f32 {
    return perlin3(vec3f(uv, 0.37), period, seed);
}

fn remap(v: f32, lo: f32, hi: f32, nlo: f32, nhi: f32) -> f32 {
    return nlo + (v - lo) / (hi - lo) * (nhi - nlo);
}

@compute @workgroup_size(4, 4, 4)
fn cs_base(@builtin(global_invocation_id) id: vec3u) {
    let dim = textureDimensions(out3);
    if (any(id >= dim)) {
        return;
    }
    let p = (vec3f(id) + 0.5) / vec3f(dim);
    // Periods 2 to 16 over the 1 km tile: 500 m lobes down to 60 m billows.
    let perlin = (perlin3(p, 2, 21u) * 0.4 + perlin3(p, 4, 1u) * 0.3 + perlin3(p, 8, 2u) * 0.2 + perlin3(p, 16, 3u) * 0.1) * 0.5 + 0.5;
    let w4 = worley3(p, 4, 4u);
    let w8 = worley3(p, 8, 5u);
    let w16 = worley3(p, 16, 6u);
    let w32 = worley3(p, 32, 7u);
    let perlin_worley = clamp(remap(perlin, w4 * 0.625 + w8 * 0.25 + w16 * 0.125 - 1.0, 1.0, 0.0, 1.0), 0.0, 1.0);
    textureStore(out3, id, vec4f(perlin_worley, w8, w16, w32));
}

@compute @workgroup_size(4, 4, 4)
fn cs_detail(@builtin(global_invocation_id) id: vec3u) {
    let dim = textureDimensions(out3);
    if (any(id >= dim)) {
        return;
    }
    let p = (vec3f(id) + 0.5) / vec3f(dim);
    textureStore(out3, id, vec4f(worley3(p, 2, 8u), worley3(p, 4, 9u), worley3(p, 8, 10u), 1.0));
}

@compute @workgroup_size(8, 8, 1)
fn cs_weather(@builtin(global_invocation_id) id: vec3u) {
    let dim = textureDimensions(out2);
    if (any(id.xy >= dim)) {
        return;
    }
    let p = (vec2f(id.xy) + 0.5) / vec2f(dim);
    // The tile is 4x the old 8 km one: 4x the periods keep the cloud sizes.
    let r = perlin2(p, 16, 11u) * 0.5 + perlin2(p, 32, 12u) * 0.3 + perlin2(p, 64, 13u) * 0.15 + perlin2(p, 128, 14u) * 0.05;
    let g = perlin2(p, 24, 15u) * 0.7 + perlin2(p, 48, 16u) * 0.3;
    let b = perlin2(p, 20, 17u) * 0.7 + perlin2(p, 40, 18u) * 0.3;
    let a = perlin2(p, 28, 19u) * 0.7 + perlin2(p, 56, 20u) * 0.3;
    // Perlin fbm clusters around 0.5: stretch so coverage sweeps the sky.
    textureStore(out2, id.xy, vec4f(clamp(r * 0.9 + 0.5, 0.0, 1.0), clamp(g * 0.5 + 0.5, 0.0, 1.0), clamp(b * 0.5 + 0.5, 0.0, 1.0), clamp(a * 0.5 + 0.5, 0.0, 1.0)));
}
