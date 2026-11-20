// Procedural sky: one fullscreen triangle at the far plane, drawn after the
// meshes with a LessEqual depth test, so it fills only pixels no geometry
// covered. Horizon-to-zenith gradient above the horizon, a slightly darker,
// ground-tinted haze below it, and a small soft sun disc. Output is linear HDR.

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

struct EnvironmentUniform {
    zenith_color: vec3f,
    fog_density: f32,
    horizon_color: vec3f,
};

@group(0) @binding(0) var<uniform> camera: CameraUniform;
@group(0) @binding(1) var<uniform> light: LightUniform;
@group(0) @binding(4) var<uniform> env: EnvironmentUniform;
// The image sky (see mesh.wgsl): params.y = 1 draws it, params.z its intensity.
struct IblUniform {
    sh: array<vec4f, 9>,
    params: vec4f,
};
@group(0) @binding(7) var<uniform> ibl: IblUniform;
@group(0) @binding(8) var ibl_specular: texture_2d<f32>;
@group(0) @binding(9) var ibl_sampler: sampler;

// The clouds' quarter-resolution result (rgb = scattered radiance, a =
// transmittance); `enabled` = 0 in views without clouds (stand-in group).
struct CloudComposite {
    enabled: u32,
};
@group(1) @binding(0) var cloud_tex: texture_2d<f32>;
@group(1) @binding(1) var cloud_sampler: sampler;
@group(1) @binding(2) var<uniform> clouds: CloudComposite;

// Sun disc radiance relative to the light colour: bright enough for bloom.
const SUN_RADIANCE: f32 = 40.0;
// Cosines of the disc's outer and inner angular radius (about 1.5 and 1 degrees).
const SUN_COS_OUTER: f32 = 0.99966;
const SUN_COS_INNER: f32 = 0.99985;

struct VsOut {
    @builtin(position) clip_pos: vec4f,
    @location(0) ndc: vec2f,
};

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> VsOut {
    // Vertices (-1,-1), (3,-1), (-1,3) cover the whole screen, at depth 1.
    let ndc = vec2f(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0;
    var out: VsOut;
    out.clip_pos = vec4f(ndc, 1.0, 1.0);
    out.ndc = ndc;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4f {
    // View ray through this pixel: near plane to mid depth (the far plane may
    // sit at infinity for some projections).
    let near = camera.inv_view_proj * vec4f(in.ndc, 0.0, 1.0);
    let mid = camera.inv_view_proj * vec4f(in.ndc, 0.5, 1.0);
    let dir = normalize(mid.xyz / mid.w - near.xyz / near.w);

    let above = mix(env.horizon_color, env.zenith_color, sqrt(max(dir.y, 0.0)));
    // Below: a slightly darker haze with a faint ground tint, so distance
    // beyond the (fogged) floor continues the sky instead of a hard band.
    let g = light.ground_color;
    let tint = mix(vec3f(1.0), g / max(max(g.r, g.g), max(g.b, 1e-4)), 0.3);
    let haze = 0.8 * env.horizon_color * tint;
    let below = mix(env.horizon_color, haze, smoothstep(0.0, 0.5, -dir.y));
    var color = select(below, above, dir.y >= 0.0);
    if (ibl.params.y > 0.5) {
        let uv = vec2f(atan2(dir.z, dir.x) / 6.2831853 + 0.5, acos(clamp(dir.y, -1.0, 1.0)) / 3.14159265);
        color = textureSampleLevel(ibl_specular, ibl_sampler, uv, 0.0).rgb;
    }

    let sun = smoothstep(SUN_COS_OUTER, SUN_COS_INNER, dot(dir, light.direction));
    color += sun * SUN_RADIANCE * light.color;
    if (clouds.enabled != 0u) {
        let c = textureSampleLevel(cloud_tex, cloud_sampler, vec2f(in.ndc.x * 0.5 + 0.5, 0.5 - in.ndc.y * 0.5), 0.0);
        color = color * c.a + c.rgb;
    }
    return vec4f(color, 1.0);
}
