//!include gbuffer.wgsl
//!include random.wgsl
// The light that a ray through the image finds, for the cells of glass_light.wgsl.

@group(2) @binding(7) var scene_color: texture_2d<f32>;
//!include screen_march.wgsl
//!include glass_light.wgsl

fn light_from(origin: vec3<f32>, depth: f32, direction: vec3<f32>, chance: f32) -> vec3<f32> {
    var start: Point;
    start.world = origin;
    start.depth = depth;
    return trace(start, direction);
}
