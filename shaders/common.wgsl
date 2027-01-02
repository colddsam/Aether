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
    // x: lamps, y: shadow cascades, z: frames since the view last started over,
    // w: flags
    counts: vec4<u32>,
    // xy: this frame's sub-pixel offset in clip space, z: distance of the near plane,
    // w: by how many pixels simplified meshes may be off, 0 if none are drawn
    jitter: vec4<f32>,
    // rgb: how much of the light fog scatters, w: from how far ahead it scatters light
    fog_color: vec4<f32>,
    // x: density, y: falloff per metre above z, z: height of full density, w: farthest distance
    fog_shape: vec4<f32>,
    // xy: turn stored depth into distance, see `view_distance`, z: 1 if orthographic,
    // w: frames since the grid of glass_light.wgsl started over
    projection: vec4<f32>,
}

// A later pass adds light from the sky and other surfaces.
const FLAG_GLOBAL_ILLUMINATION = 1u;
// That pass also adds glossy reflections, except on smooth surfaces.
const FLAG_GLOSSY = 2u;
// Global illumination also has the reflections of smooth surfaces.
const FLAG_MIRRORS = 4u;
// Surfaces that light passes through find reflected light in a grid of their own.
const FLAG_GLASS_LIGHT = 8u;
// There is fog, which those surfaces have to add to themselves.
const FLAG_FOG = 16u;

// Every light but the sun.
struct Lamp {
    // xyz: world position, w: range
    position_range: vec4<f32>,
    // rgb: colour times intensity, w: which of the following kinds it is
    color: vec4<f32>,
    // Spot: xyz: where it shines, w: cosine at the edge of its cone.
    // Area: xyz: half of its width as a vector, w: its surface.
    first: vec4<f32>,
    // Spot: x: sharpness of its edge.
    // Area: xyz: half of its height as a vector, w: 1 if it is an ellipse.
    second: vec4<f32>,
    // x: the first of its tiles in the shadow maps, or -1 without room there, or -2 if it casts
    // no shadows, y: how many tiles, z: radius of a ball that makes shadows as soft.
    shadow: vec4<f32>,
}

const SPOT = 1.0;
const AREA = 2.0;

// Where an area light shines. It sends nothing to the other side.
fn lamp_ahead(lamp: Lamp) -> vec3<f32> {
    return normalize(cross(lamp.second.xyz, lamp.first.xyz));
}

// Inverse square laws never end, so this brings light to exactly zero at the lamp's range.
fn lamp_window(lamp: Lamp, squared: f32) -> f32 {
    let ratio = squared / (lamp.position_range.w * lamp.position_range.w);
    return saturate(1.0 - ratio * ratio);
}

// The share of a lamp's intensity that arrives, as if all of its light came from the middle.
// `offset` leads to the lamp, and `squared` is the square of the distance to count with.
fn lamp_strength(lamp: Lamp, offset: vec3<f32>, squared: f32) -> f32 {
    let window = lamp_window(lamp, squared);
    if lamp.color.w == SPOT || lamp.color.w == AREA {
        let away = -offset * inverseSqrt(max(dot(offset, offset), 1.0e-8));
        if lamp.color.w == SPOT {
            let inside = (dot(away, lamp.first.xyz) - lamp.first.w) * lamp.second.x;
            return window * window / squared * smoothstep(0.0, 1.0, inside);
        }
        // Exact in front of the middle of a disc.
        let share = max(dot(away, lamp_ahead(lamp)), 0.0);
        return window * window * share / (squared + lamp.first.w / PI);
    }
    return window * window / squared;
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

fn viewer_right(frame: Frame) -> vec3<f32> {
    return vec3<f32>(frame.view[0].x, frame.view[1].x, frame.view[2].x);
}

fn viewer_up(frame: Frame) -> vec3<f32> {
    return vec3<f32>(frame.view[0].y, frame.view[1].y, frame.view[2].y);
}

fn viewer_back(frame: Frame) -> vec3<f32> {
    return vec3<f32>(frame.view[0].z, frame.view[1].z, frame.view[2].z);
}

fn is_flat(frame: Frame) -> bool {
    return frame.projection.z > 0.0;
}

// Distance along the view, from depth as it is stored: 1 at the near plane, 0 at the end.
fn view_distance(frame: Frame, depth: f32) -> f32 {
    if is_flat(frame) {
        return frame.projection.x - depth * frame.projection.y;
    }
    return frame.projection.y / max(depth - frame.projection.x, 1.0e-12);
}

// The other way round.
fn stored_depth(frame: Frame, distance: f32) -> f32 {
    if is_flat(frame) {
        return (frame.projection.x - distance) / frame.projection.y;
    }
    return frame.projection.x + frame.projection.y / distance;
}

// Distance along the view of a point in clip space.
fn clip_distance(frame: Frame, clip: vec4<f32>) -> f32 {
    if is_flat(frame) {
        return frame.projection.x - clip.z * frame.projection.y;
    }
    return clip.w;
}

// How far inside of its mesh a point of the image may lie. Shadow maps and rays know meshes in more
// detail than the image shows, and round ones shrink with each triangle that is left out.
fn detail_room(frame: Frame, world: vec3<f32>) -> f32 {
    let distance = select(length(world - frame.camera.xyz), 1.0, is_flat(frame));
    return frame.jitter.w * distance * 2.0 / (frame.viewport.y * frame.viewport.w);
}

// Unit vector from a point to the viewer.
fn towards_viewer(frame: Frame, world: vec3<f32>) -> vec3<f32> {
    if is_flat(frame) {
        return viewer_back(frame);
    }
    return normalize(frame.camera.xyz - world);
}

// What is seen at one place of the image: everything at `start + direction * distance`.
struct ViewLine {
    // Relative to the camera.
    start: vec3<f32>,
    // With a length of 1 along the view.
    direction: vec3<f32>,
}

// `place` is in clip space, divided by the projection's scale.
fn view_line(frame: Frame, place: vec2<f32>) -> ViewLine {
    let right = viewer_right(frame);
    let up = viewer_up(frame);
    let back = viewer_back(frame);
    if is_flat(frame) {
        return ViewLine(right * place.x + up * place.y, -back);
    }
    return ViewLine(vec3<f32>(0.0), right * place.x + up * place.y - back);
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
