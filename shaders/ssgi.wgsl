//!include gbuffer.wgsl
//!include random.wgsl
// Global illumination from the image itself: rays march through the depth buffer and collect
// the light of the pixels they hit. Rays that leave the image see the sky.

@group(2) @binding(0) var scene_color: texture_2d<f32>;
@group(2) @binding(1) var out_diffuse: texture_storage_2d<rgba16float, write>;
@group(2) @binding(2) var out_glossy: texture_storage_2d<rgba16float, write>;

const RAYS = 2;
const STEPS = 12;

fn trace(origin: Point, direction: vec3<f32>) -> vec3<f32> {
    // Reaches further in the distance, where the same length covers fewer pixels.
    let reach = max(origin.depth, 2.0);
    let start = random();
    var before = 0.0;
    for (var i = 0; i < STEPS; i++) {
        let t = (f32(i) + start + 0.05) / f32(STEPS);
        let distance = reach * t * t;
        let at = origin.world + direction * distance;
        let clip = frame.view_proj * vec4<f32>(at, 1.0);
        if clip.z >= clip.w {
            break;
        }
        let uv = clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5;
        if any(uv < vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0)) {
            break;
        }
        let pixel = vec2<i32>(uv * frame.viewport.xy);
        let depth = view_depth(pixel);
        let ahead = clip_distance(frame, clip);
        let behind = ahead - depth;
        // How far behind a surface still counts as inside of it.
        let thickness = (distance - before) * 1.5 + 0.02 * ahead;
        if depth > 0.0 && behind > 0.002 * ahead && behind < thickness {
            let stored = textureLoad(scene_normal, pixel, 0);
            // The back of a surface is dark.
            let faces = dot(decode_normal(stored.xy), direction) < 0.0 && stored.w > 0.0;
            return select(vec3<f32>(0.0), textureLoad(scene_color, pixel, 0).rgb, faces);
        }
        before = distance;
    }
    return sky_color(frame, direction, 0.0) * frame.sun_direction.w;
}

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
