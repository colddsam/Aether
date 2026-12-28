// Builds the depth pyramid. Each texel holds the farthest depth of the area it covers, which
// is the smallest value because depth is reversed.

@group(0) @binding(0) var depth: texture_depth_2d;
@group(0) @binding(1) var finer: texture_2d<f32>;
@group(0) @binding(2) var coarser: texture_storage_2d<r32float, write>;

// The first level is the largest power of two that fits into the screen, so each of its
// texels covers up to three pixels each way.
@compute @workgroup_size(8, 8)
fn from_depth(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(coarser);
    if any(id.xy >= size) {
        return;
    }
    let source = textureDimensions(depth);
    let first = id.xy * source / size;
    let last = min(((id.xy + 1u) * source + size - 1u) / size, source);
    var farthest = 1.0;
    for (var y = first.y; y < last.y; y++) {
        for (var x = first.x; x < last.x; x++) {
            farthest = min(farthest, textureLoad(depth, vec2<u32>(x, y), 0));
        }
    }
    textureStore(coarser, id.xy, vec4<f32>(farthest));
}

@compute @workgroup_size(8, 8)
fn from_finer(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(coarser)) {
        return;
    }
    // One side may already be a single texel.
    let limit = textureDimensions(finer) - 1u;
    var farthest = 1.0;
    for (var i = 0u; i < 4u; i++) {
        let at = min(id.xy * 2u + vec2<u32>(i & 1u, i >> 1u), limit);
        farthest = min(farthest, textureLoad(finer, at, 0).r);
    }
    textureStore(coarser, id.xy, vec4<f32>(farthest));
}
