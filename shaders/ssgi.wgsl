//!include gbuffer.wgsl
//!include random.wgsl
// Global illumination from the image itself: rays march through the depth buffer and collect
// the light of the pixels they hit. Rays that leave the image see the sky.

@group(2) @binding(0) var scene_color: texture_2d<f32>;
@group(2) @binding(1) var out_diffuse: texture_storage_2d<rgba16float, write>;
@group(2) @binding(2) var out_glossy: texture_storage_2d<rgba16float, write>;

const RAYS = 2;
//!include screen_march.wgsl

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let half_pixel = vec2<i32>(id.xy);
    if any(id.xy >= textureDimensions(out_diffuse)) {
        return;
    }
    var origin = point_at(full_pixel(half_pixel));
    var sum = vec3<f32>(0.0);
    if origin.depth > 0.0 {
        seed_random(id.xy, frame.counts.z, 0u);
        origin.world += origin.normal * 0.004 * origin.depth;
        for (var i = 0; i < RAYS; i++) {
            // Single bright pixels would show as sparkles.
            sum += min(trace(origin, cosine_direction(origin.normal)), vec3<f32>(20.0));
        }
    }
    textureStore(out_diffuse, half_pixel, vec4<f32>(sum / f32(RAYS), 1.0));
    textureStore(out_glossy, half_pixel, vec4<f32>(0.0));
}
