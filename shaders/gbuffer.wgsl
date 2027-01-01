//!include common.wgsl
// Reads back what the scene passes stored, for passes that work at half resolution.

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var scene_depth: texture_depth_2d;
@group(1) @binding(1) var scene_normal: texture_2d<f32>;
@group(1) @binding(2) var scene_albedo: texture_2d<f32>;
@group(1) @binding(3) var scene_motion: texture_2d<f32>;

struct Point {
    world: vec3<f32>,
    // Distance along the view direction; 0 if there is only sky.
    depth: f32,
    normal: vec3<f32>,
    roughness: f32,
    // Unit vector to the camera.
    view: vec3<f32>,
}

// What lies behind a place on the screen (0 to 1).
fn line_at(uv: vec2<f32>) -> ViewLine {
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    return view_line(frame, (ndc - frame.jitter.xy) / frame.viewport.zw);
}

fn view_depth(pixel: vec2<i32>) -> f32 {
    let depth = textureLoad(scene_depth, pixel, 0);
    return select(0.0, view_distance(frame, depth), depth > 0.0);
}

fn point_at(pixel: vec2<i32>) -> Point {
    var out: Point;
    let stored = textureLoad(scene_normal, pixel, 0);
    // Grid lines and the like have depth without a surface.
    out.depth = select(view_depth(pixel), 0.0, stored.w == 0.0);
    let line = line_at((vec2<f32>(pixel) + 0.5) / frame.viewport.xy);
    out.world = frame.camera.xyz + line.start + line.direction * out.depth;
    out.normal = decode_normal(stored.xy);
    out.roughness = stored.w;
    out.view = -normalize(line.direction);
    return out;
}

// The full-resolution pixel that stands for one at half resolution.
fn full_pixel(half_pixel: vec2<i32>) -> vec2<i32> {
    return min(half_pixel * 2, vec2<i32>(frame.viewport.xy) - 1);
}

struct Reflectance {
    diffuse: vec3<f32>,
    f0: vec3<f32>,
}

fn reflectance_at(pixel: vec2<i32>) -> Reflectance {
    let stored = textureLoad(scene_albedo, pixel, 0);
    return Reflectance(stored.rgb * (1.0 - stored.a), mix(vec3<f32>(0.04), stored.rgb, stored.a));
}
