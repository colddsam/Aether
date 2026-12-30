// Shared by every shader: the per-frame uniform, light data and the procedural sky.
// The Rust mirror of these structs is in crates/aether_render/src/gpu_types.rs.

struct Frame {
    // Includes this frame's sub-pixel offset, like `inv_view_proj`.
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    view: mat4x4<f32>,
    // Without the sub-pixel offset.
    steady_view_proj: mat4x4<f32>,
    inv_steady_view_proj: mat4x4<f32>,
    // The steady matrix of the previous frame.
    previous_view_proj: mat4x4<f32>,
    // By cascade.
    shadow_view_proj: array<mat4x4<f32>, 4>,
    // View depth where each cascade ends.
    cascade_ends: vec4<f32>,
    // World size of a shadow map texel in each cascade.
    shadow_texels: vec4<f32>,
    // xyz: camera position, w: near distance of the cluster grid
    camera: vec4<f32>,
    // xy: viewport size in pixels, zw: projection scale (proj[0][0], proj[1][1])
    viewport: vec4<f32>,
    // xyz: direction towards the sun, w: ambient multiplier
    sun_direction: vec4<f32>,
    // rgb: sun colour times intensity (black without a sun), w: linear exposure
    sun_color: vec4<f32>,
    zenith: vec4<f32>,
    horizon: vec4<f32>,
    ground: vec4<f32>,
    // x: point lights, y: shadow cascades, z: frames since the view last started over,
    // w: flags
    counts: vec4<u32>,
    // xy: this frame's sub-pixel offset in clip space, z: distance of the near plane
    jitter: vec4<f32>,
    // rgb: how much of the light fog scatters, w: from how far ahead it scatters light
    fog_color: vec4<f32>,
    // x: density, y: falloff per metre above z, z: height of full density, w: farthest distance
    fog_shape: vec4<f32>,
}

// A later pass adds light from the sky and other surfaces.
const FLAG_GLOBAL_ILLUMINATION = 1u;
// That pass also adds glossy reflections, except on smooth surfaces.
const FLAG_GLOSSY = 2u;
// Global illumination also has the reflections of smooth surfaces.
const FLAG_MIRRORS = 4u;

struct PointLight {
    // xyz: world position, w: range
    position_range: vec4<f32>,
    // rgb: colour times intensity
    color: vec4<f32>,
}

const CLUSTERS_X = 16u;
const CLUSTERS_Y = 9u;
const CLUSTERS_Z = 24u;
const CLUSTER_FAR = 500.0;
const MAX_CLUSTER_LIGHTS = 31u;

struct Cluster {
    count: u32,
    lights: array<u32, 31>,
}

const PI = 3.14159265359;

// `blur` (0 to 1) widens the horizon, which approximates rough reflections.
fn sky_color(frame: Frame, direction: vec3<f32>, blur: f32) -> vec3<f32> {
    let up = direction.y;
    let above = mix(frame.horizon.rgb, frame.zenith.rgb, pow(clamp(up, 0.0, 1.0), 0.55));
    let width = mix(0.015, 0.9, blur);
    return mix(frame.ground.rgb, above, smoothstep(-width, width, up));
}

// Karis' analytic fit of the environment BRDF.
fn environment_brdf(f0: vec3<f32>, roughness: f32, n_dot_v: f32) -> vec3<f32> {
    let r = roughness * vec4<f32>(-1.0, -0.0275, -0.572, 0.022)
        + vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let a = min(r.x * r.x, exp2(-9.28 * n_dot_v)) * r.x + r.y;
    let ab = vec2<f32>(-1.04, 1.04) * a + r.zw;
    return f0 * ab.x + ab.y;
}

// Unit vectors as two numbers from -1 to 1.
fn encode_normal(n: vec3<f32>) -> vec2<f32> {
    let p = n.xy / (abs(n.x) + abs(n.y) + abs(n.z));
    let folded = (1.0 - abs(p.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
    return select(folded, p, n.z >= 0.0);
}

fn decode_normal(e: vec2<f32>) -> vec3<f32> {
    let z = 1.0 - abs(e.x) - abs(e.y);
    let t = max(-z, 0.0);
    return normalize(vec3<f32>(e + select(vec2<f32>(t), vec2<f32>(-t), e >= vec2<f32>(0.0)), z));
}

// The part of glossy reflections that rays through the scene take over from the sky.
fn traced_gloss(roughness: f32) -> f32 {
    return smoothstep(0.2, 0.35, roughness);
}

struct FullscreenOutput {
    // Some passes compare the depth for equality.
    @invariant @builtin(position) position: vec4<f32>,
    @location(0) ndc: vec2<f32>,
}

// One triangle that covers the screen.
fn fullscreen(index: u32, depth: f32) -> FullscreenOutput {
    let ndc = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u)) * 2.0 - 1.0;
    return FullscreenOutput(vec4<f32>(ndc, depth, 1.0), ndc);
}
