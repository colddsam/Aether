// How a fragment of a surface that light passes through is stored in three numbers: its light,
// its depth with the samples it covers, and its opacity with the number of the next one.

const GLASS_NODE = 3u;
// Opacity takes 9 bits, which leaves 23 for the next one.
const GLASS_MOST = 8388607u;

// Three numbers of 9 bits that share an exponent of 5.
fn pack_light(color: vec3<f32>) -> u32 {
    let peak = max(color.r, max(color.g, color.b));
    if peak < 1.0e-5 {
        return 0u;
    }
    let exponent = clamp(i32(floor(log2(peak))) + 1, -15, 16);
    let scaled = color * exp2(f32(9 - exponent)) + 0.5;
    let parts = min(vec3<u32>(max(scaled, vec3<f32>(0.0))), vec3<u32>(511u));
    return parts.r | (parts.g << 9u) | (parts.b << 18u) | (u32(exponent + 15) << 27u);
}

fn unpack_light(light: u32) -> vec3<f32> {
    let parts = vec3<u32>(light & 511u, (light >> 9u) & 511u, (light >> 18u) & 511u);
    return vec3<f32>(parts) * exp2(f32(light >> 27u) - 24.0);
}

// Larger numbers are nearer.
fn pack_depth(depth: f32, samples: u32) -> u32 {
    return (bitcast<u32>(max(depth, 0.0)) & 0xfffffff0u) | (samples & 15u);
}

fn pack_link(opacity: f32, next: u32) -> u32 {
    return (u32(saturate(opacity) * 511.0 + 0.5) << 23u) | next;
}
