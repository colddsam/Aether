//!include common.wgsl
//!include glass_node.wgsl
// Sorts the fragments that glass_store.wgsl kept for each pixel, and blends them over the image.
// The blend state multiplies what is there by 1 - alpha.

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var<storage, read> heads: array<u32>;
@group(1) @binding(1) var<storage, read> nodes: array<u32>;

// The nearest this many are sorted, where each sample counts. Further ones shine through them in any order.
const SORTED = 32u;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> FullscreenOutput {
    return fullscreen(index, 0.0);
}

// 1 for each sample that a fragment covers.
fn coverage(depth: u32) -> vec4<f32> {
    return vec4<f32>((vec4<u32>(depth) >> vec4<u32>(0u, 1u, 2u, 3u)) & vec4<u32>(1u));
}

// Fragments at the same depth need an order as well, or they would flicker.
fn is_nearer(a: vec3<u32>, b: vec3<u32>) -> bool {
    let depth_a = a.y & 0xfffffff0u;
    let depth_b = b.y & 0xfffffff0u;
    return depth_a > depth_b || (depth_a == depth_b && a.x > b.x);
}

@fragment
fn fragment(in: FullscreenOutput) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(in.position.xy);
    var node = heads[1u + pixel.x + pixel.y * u32(frame.viewport.x)];
    if node == 0u {
        discard;
    }
    // Light, depth and opacity, from near to far.
    var kept: array<vec3<u32>, 32>;
    var count = 0u;
    var far_light = vec3<f32>(0.0);
    // What comes through the far ones, for each sample.
    var far_through = vec4<f32>(1.0);
    while node != 0u {
        let at = node * GLASS_NODE;
        var one = vec3<u32>(nodes[at], nodes[at + 1u], nodes[at + 2u]);
        node = one.z & GLASS_MOST;
        one.z >>= 23u;
        if count == SORTED {
            let last = kept[SORTED - 1u];
            var out = one;
            if is_nearer(one, last) {
                out = last;
                count -= 1u;
            }
            let hides = coverage(out.y) * (f32(out.z) / 511.0);
            far_light = unpack_light(out.x) * dot(coverage(out.y), vec4<f32>(0.25))
                + far_light * (1.0 - dot(hides, vec4<f32>(0.25)));
            far_through *= 1.0 - hides;
            if count == SORTED {
                continue;
            }
        }
        var place = count;
        while place > 0u && is_nearer(one, kept[place - 1u]) {
            kept[place] = kept[place - 1u];
            place -= 1u;
        }
        kept[place] = one;
        count += 1u;
    }
    var light = vec3<f32>(0.0);
    var through = vec4<f32>(1.0);
    for (var i = 0u; i < count; i++) {
        let covered = coverage(kept[i].y);
        light += unpack_light(kept[i].x) * dot(through * covered, vec4<f32>(0.25));
        through *= 1.0 - covered * (f32(kept[i].z) / 511.0);
    }
    light += far_light * dot(through, vec4<f32>(0.25));
    through *= far_through;
    return vec4<f32>(light, 1.0 - dot(through, vec4<f32>(0.25)));
}
