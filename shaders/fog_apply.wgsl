//!include common.wgsl
// Puts the finished fog in front of the image. The blend state multiplies the image by alpha.

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var fog: texture_3d<f32>;
@group(1) @binding(1) var linear_clamp: sampler;
@group(1) @binding(2) var scene_depth: texture_depth_2d;

//!include fog_lookup.wgsl

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> FullscreenOutput {
    return fullscreen(index, 0.0);
}

// How far ahead the image is where nothing was drawn. The ground of the sky has no depth, but it
// is seen as a plane at height zero, which is where the grid lies.
fn background_depth(ndc: vec2<f32>) -> f32 {
    let line = view_line(frame, ndc / frame.viewport.zw);
    let height = frame.camera.y + line.start.y;
    // Metres downwards for each metre ahead.
    let down = -line.direction.y;
    if down <= 0.0 || height <= 0.0 {
        return frame.fog_shape.w;
    }
    return min(height / down, frame.fog_shape.w);
}

@fragment
fn fragment(in: FullscreenOutput) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(in.position.xy);
    let stored = textureLoad(scene_depth, pixel, 0);
    let farthest = frame.fog_shape.w;
    let depth =
        select(background_depth(in.ndc), view_distance(frame, stored), stored > 0.0);
    let shift = fog_shift(fog, in.position.xy, frame.counts.z);
    return fog_until(fog, linear_clamp, in.position.xy / frame.viewport.xy + shift, depth, farthest);
}
