// Shared by every shader: the per-frame uniform, light data and the procedural sky.
// The Rust mirror of these structs is in crates/aether_render/src/gpu_types.rs.

struct Frame {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    view: mat4x4<f32>,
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
    // x: number of point lights
    counts: vec4<u32>,
}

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

struct FullscreenOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) ndc: vec2<f32>,
}

// One triangle that covers the screen.
fn fullscreen(index: u32, depth: f32) -> FullscreenOutput {
    let ndc = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u)) * 2.0 - 1.0;
    return FullscreenOutput(vec4<f32>(ndc, depth, 1.0), ndc);
}
