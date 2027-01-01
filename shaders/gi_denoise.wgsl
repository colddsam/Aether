//!include gbuffer.wgsl
// Smooths global illumination: first over time, then between neighbours on the same surface.

@group(2) @binding(0) var diffuse_in: texture_2d<f32>;
@group(2) @binding(1) var glossy_in: texture_2d<f32>;
@group(2) @binding(2) var diffuse_out: texture_storage_2d<rgba16float, write>;
@group(2) @binding(3) var glossy_out: texture_storage_2d<rgba16float, write>;
// Only for `accumulate`. Results of the last frame, with the number of frames in alpha, and
// the normal, view depth and roughness they belong to.
@group(3) @binding(0) var diffuse_history: texture_2d<f32>;
@group(3) @binding(1) var glossy_history: texture_2d<f32>;
@group(3) @binding(2) var surface_history: texture_2d<f32>;
@group(3) @binding(3) var surface_out: texture_storage_2d<rgba16float, write>;
// Only for the steps after it: what `accumulate` has just written there. Reading this costs less
// than working out surfaces anew for each neighbour.
@group(3) @binding(0) var surfaces: texture_2d<f32>;

const MOST_FRAMES = 32.0;

// The nearest number that the textures can hold. Devices may round towards zero, and an average
// that is rounded down in every frame gets darker.
fn stored_exactly(light: vec4<f32>) -> vec4<f32> {
    return bitcast<vec4<f32>>((bitcast<vec4<u32>>(light) + 0x1000u) & vec4<u32>(0xffffe000u));
}

@compute @workgroup_size(8, 8)
fn accumulate(@builtin(global_invocation_id) id: vec3<u32>) {
    let half_pixel = vec2<i32>(id.xy);
    let size = vec2<i32>(textureDimensions(diffuse_out));
    if any(half_pixel >= size) {
        return;
    }
    let pixel = full_pixel(half_pixel);
    let p = point_at(pixel);
    var diffuse = vec4<f32>(textureLoad(diffuse_in, half_pixel, 0).rgb, 1.0);
    var glossy = vec4<f32>(textureLoad(glossy_in, half_pixel, 0).rgb, 1.0);
    if p.depth > 0.0 && frame.counts.z > 0u {
        let uv = (vec2<f32>(pixel) + 0.5) / frame.viewport.xy
            - textureLoad(scene_motion, pixel, 0).xy;
        let expected = clip_distance(frame, frame.previous_view_proj * vec4<f32>(p.world, 1.0));
        // Interpolates between the old texels that show the same surface.
        let place = uv * frame.viewport.xy * 0.5 - 0.25;
        let first = floor(place);
        let part = place - first;
        var old_diffuse = vec4<f32>(0.0);
        var old_glossy = vec4<f32>(0.0);
        var total = 0.0;
        for (var i = 0; i < 4; i++) {
            let corner = vec2<i32>(i & 1, i >> 1u);
            let at = vec2<i32>(first) + corner;
            if any(at < vec2<i32>(0)) || any(at >= size) {
                continue;
            }
            let surface = textureLoad(surface_history, at, 0);
            if surface.z <= 0.0 || abs(surface.z - expected) > 0.05 * expected
                || dot(decode_normal(surface.xy), p.normal) < 0.8
            {
                continue;
            }
            let shares = mix(1.0 - part, part, vec2<f32>(corner));
            let weight = shares.x * shares.y + 1.0e-4;
            old_diffuse += textureLoad(diffuse_history, at, 0) * weight;
            old_glossy += textureLoad(glossy_history, at, 0) * weight;
            total += weight;
        }
        if total > 0.01 {
            old_diffuse /= total;
            old_glossy /= total;
            let frames = min(old_diffuse.a + 1.0, MOST_FRAMES);
            diffuse = vec4<f32>(mix(old_diffuse.rgb, diffuse.rgb, 1.0 / frames), frames);
            // Reflections move differently from the surface, so they may not lag as long.
            // Those of mirrors have no noise.
            let most = max(mix(6.0, MOST_FRAMES, p.roughness) * smoothstep(0.0, 0.2, p.roughness), 1.0);
            let glossy_frames = min(old_glossy.a + 1.0, most);
            glossy = vec4<f32>(mix(old_glossy.rgb, glossy.rgb, 1.0 / glossy_frames), glossy_frames);
        }
    }
    textureStore(diffuse_out, half_pixel, stored_exactly(diffuse));
    textureStore(glossy_out, half_pixel, stored_exactly(glossy));
    textureStore(surface_out, half_pixel, vec4<f32>(encode_normal(p.normal), p.depth, p.roughness));
}

fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

struct Surface {
    // Relative to the camera.
    place: vec3<f32>,
    depth: f32,
    normal: vec3<f32>,
    roughness: f32,
}

fn surface_at(half_pixel: vec2<i32>) -> Surface {
    let stored = textureLoad(surfaces, half_pixel, 0);
    let line = line_at((vec2<f32>(full_pixel(half_pixel)) + 0.5) / frame.viewport.xy);
    return Surface(line.start + line.direction * stored.z, stored.z, decode_normal(stored.xy), stored.w);
}

// One step of an a-trous filter: a 3 by 3 kernel whose samples are `stride` apart.
fn blur(id: vec2<u32>, stride: i32) {
    let half_pixel = vec2<i32>(id);
    let size = vec2<i32>(textureDimensions(diffuse_out));
    if any(half_pixel >= size) {
        return;
    }
    let p = surface_at(half_pixel);
    let diffuse = textureLoad(diffuse_in, half_pixel, 0);
    let glossy = textureLoad(glossy_in, half_pixel, 0);
    var diffuse_sum = diffuse.rgb * 0.25;
    var glossy_sum = glossy.rgb * 0.25;
    var diffuse_weight = 0.25;
    var glossy_weight = 0.25;
    if p.depth > 0.0 {
        // The more frames there are, the more a difference in brightness is real.
        let trust = sqrt(diffuse.a);
        let center = luminance(diffuse.rgb);
        for (var y = -1; y <= 1; y++) {
            for (var x = -1; x <= 1; x++) {
                let at = half_pixel + vec2<i32>(x, y) * stride;
                if (x == 0 && y == 0) || any(at < vec2<i32>(0)) || any(at >= size) {
                    continue;
                }
                let q = surface_at(at);
                if q.depth <= 0.0 {
                    continue;
                }
                let kernel = select(0.0625, 0.125, x == 0 || y == 0);
                let plane = abs(dot(q.place - p.place, p.normal)) / (0.01 * p.depth);
                let facing = pow(saturate(dot(p.normal, q.normal)), 32.0);
                let same = kernel * facing * exp(-plane);
                let sample_diffuse = textureLoad(diffuse_in, at, 0);
                // The same seen from either side, or light would be lost.
                let there = luminance(sample_diffuse.rgb);
                let change = abs(there - center) / (0.5 * (there + center) + 0.02);
                let weight = same * exp(-change * trust * 0.35);
                diffuse_sum += sample_diffuse.rgb * weight;
                diffuse_weight += weight;
                let narrow = same * smoothstep(0.1, 0.6, p.roughness);
                glossy_sum += textureLoad(glossy_in, at, 0).rgb * narrow;
                glossy_weight += narrow;
            }
        }
    }
    textureStore(diffuse_out, half_pixel, vec4<f32>(diffuse_sum / diffuse_weight, diffuse.a));
    textureStore(glossy_out, half_pixel, vec4<f32>(glossy_sum / glossy_weight, glossy.a));
}

@compute @workgroup_size(8, 8)
fn blur_1(@builtin(global_invocation_id) id: vec3<u32>) {
    blur(id.xy, 1);
}

@compute @workgroup_size(8, 8)
fn blur_2(@builtin(global_invocation_id) id: vec3<u32>) {
    blur(id.xy, 2);
}

@compute @workgroup_size(8, 8)
fn blur_4(@builtin(global_invocation_id) id: vec3<u32>) {
    blur(id.xy, 4);
}
