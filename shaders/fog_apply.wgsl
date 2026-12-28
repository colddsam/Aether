//!include common.wgsl
// Puts the finished fog in front of the image. The blend state multiplies the image by alpha.

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var fog: texture_3d<f32>;
@group(1) @binding(1) var linear_clamp: sampler;
@group(1) @binding(2) var scene_depth: texture_depth_2d;

const NEAREST = 0.2;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> FullscreenOutput {
    return fullscreen(index, 0.0);
}

// How far ahead the image is where nothing was drawn. The ground of the sky has no depth, but it
// is seen as a plane at height zero, which is where the grid lies.
fn background_depth(ndc: vec2<f32>) -> f32 {
    let place = ndc / frame.viewport.zw;
    // Metres downwards for each metre ahead.
    let down = frame.view[1].z - frame.view[1].x * place.x - frame.view[1].y * place.y;
    if down <= 0.0 || frame.camera.y <= 0.0 {
        return frame.fog_shape.w;
    }
    return min(frame.camera.y / down, frame.fog_shape.w);
}

@fragment
fn fragment(in: FullscreenOutput) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(in.position.xy);
    let stored = textureLoad(scene_depth, pixel, 0);
    let farthest = frame.fog_shape.w;
    let depth =
        select(background_depth(in.ndc), frame.jitter.z / max(stored, 1.0e-12), stored > 0.0);
    let slices = f32(textureDimensions(fog).z);
    let slice = log(max(depth, NEAREST) / NEAREST) / log(farthest / NEAREST);
    // A texel holds everything up to the far end of its cell.
    let z = slice - 0.5 / slices;
    // Hides the edges between cells.
    let noise = fract(52.9829189 * fract(dot(in.position.xy + f32(frame.counts.z % 64u) * 5.588238, vec2<f32>(0.06711056, 0.00583715)))) - 0.5;
    let shift = noise / vec2<f32>(textureDimensions(fog).xy);
    let place = vec3<f32>(in.position.xy / frame.viewport.xy + shift, saturate(z));
    let sampled = textureSampleLevel(fog, linear_clamp, place, 0.0);
    // Between the camera and the end of the first cell.
    let start = saturate(depth / (NEAREST * pow(farthest / NEAREST, 1.0 / slices)));
    return vec4<f32>(sampled.rgb * start, mix(1.0, sampled.a, start));
}
