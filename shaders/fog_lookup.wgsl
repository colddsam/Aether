// Reads the finished fog of `volumetric_froxel.wgsl`. Includes need common.wgsl.

const FOG_NEAREST = 0.2;

// Light that the fog between the camera and a depth sends, and the share of what is behind it
// that comes through. `uv` is the place on the screen.
fn fog_until(
    fog: texture_3d<f32>,
    linear_clamp: sampler,
    uv: vec2<f32>,
    depth: f32,
    farthest: f32,
) -> vec4<f32> {
    let slices = f32(textureDimensions(fog).z);
    let slice = log(max(depth, FOG_NEAREST) / FOG_NEAREST) / log(farthest / FOG_NEAREST);
    // A texel holds everything up to the far end of its cell.
    let z = slice - 0.5 / slices;
    let sampled = textureSampleLevel(fog, linear_clamp, vec3<f32>(uv, saturate(z)), 0.0);
    // Between the camera and the end of the first cell.
    let start = saturate(depth / (FOG_NEAREST * pow(farthest / FOG_NEAREST, 1.0 / slices)));
    return vec4<f32>(sampled.rgb * start, mix(1.0, sampled.a, start));
}

// A small shift on the screen, which hides the edges between cells.
fn fog_shift(fog: texture_3d<f32>, pixel: vec2<f32>, frame_index: u32) -> vec2<f32> {
    let moved = pixel + f32(frame_index % 64u) * 5.588238;
    let noise = fract(52.9829189 * fract(dot(moved, vec2<f32>(0.06711056, 0.00583715)))) - 0.5;
    return noise / vec2<f32>(textureDimensions(fog).xy);
}
