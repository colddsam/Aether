//!include common.wgsl
// Temporal anti-aliasing: blends each frame, drawn with a different sub-pixel offset, into the
// frames before it.

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var color: texture_2d<f32>;
@group(1) @binding(1) var depth: texture_depth_2d;
@group(1) @binding(2) var motion: texture_2d<f32>;
@group(1) @binding(3) var history: texture_2d<f32>;
@group(1) @binding(4) var linear_clamp: sampler;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> FullscreenOutput {
    return fullscreen(index, 0.0);
}

fn to_ycocg(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        dot(c, vec3<f32>(0.25, 0.5, 0.25)),
        dot(c, vec3<f32>(0.5, 0.0, -0.5)),
        dot(c, vec3<f32>(-0.25, 0.5, -0.25)),
    );
}

fn from_ycocg(c: vec3<f32>) -> vec3<f32> {
    let t = c.x - c.z;
    return vec3<f32>(t + c.y, c.x + c.z, t - c.y);
}

// Compresses highlights, so that a few very bright samples do not outweigh all others.
fn compress(c: vec3<f32>) -> vec3<f32> {
    return c / (1.0 + max(c.r, max(c.g, c.b)));
}

fn expand(c: vec3<f32>) -> vec3<f32> {
    return c / max(1.0 - max(c.r, max(c.g, c.b)), 1.0e-4);
}

// Catmull-Rom filter from nine bilinear samples; keeps the image sharp while it moves.
fn sample_history(uv: vec2<f32>, size: vec2<f32>) -> vec3<f32> {
    let position = uv * size;
    let center = floor(position - 0.5) + 0.5;
    let f = position - center;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let w12 = w1 + w2;
    let columns = array<vec2<f32>, 3>(center - 1.0, center + w2 / w12, center + 2.0);
    let weights = array<vec2<f32>, 3>(w0, w12, w3);
    var sum = vec3<f32>(0.0);
    for (var y = 0; y < 3; y++) {
        for (var x = 0; x < 3; x++) {
            let at = vec2<f32>(columns[x].x, columns[y].y) / size;
            let weight = weights[x].x * weights[y].y;
            sum += textureSampleLevel(history, linear_clamp, at, 0.0).rgb * weight;
        }
    }
    return max(sum, vec3<f32>(0.0));
}

@fragment
fn fragment(in: FullscreenOutput) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(color));
    let limit = vec2<i32>(textureDimensions(color)) - 1;
    let pixel = vec2<i32>(in.position.xy);
    let uv = in.position.xy / size;

    // Statistics of the neighbourhood, and its nearest surface, whose motion also covers the
    // blended pixels along its edge.
    var mean = vec3<f32>(0.0);
    var square = vec3<f32>(0.0);
    var nearest = pixel;
    var nearest_depth = -1.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let at = clamp(pixel + vec2<i32>(x, y), vec2<i32>(0), limit);
            let c = to_ycocg(compress(textureLoad(color, at, 0).rgb));
            mean += c;
            square += c * c;
            let d = textureLoad(depth, at, 0);
            if d > nearest_depth {
                nearest_depth = d;
                nearest = at;
            }
        }
    }
    mean /= 9.0;
    let deviation = sqrt(max(square / 9.0 - mean * mean, vec3<f32>(0.0)));
    let now = textureLoad(color, pixel, 0).rgb;

    var movement = textureLoad(motion, nearest, 0).xy;
    if nearest_depth <= 0.0 && is_flat(frame) {
        // It is the same everywhere.
        movement = vec2<f32>(0.0);
    } else if nearest_depth <= 0.0 {
        // The sky moves only with the camera.
        let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
        let near = frame.inv_steady_view_proj * vec4<f32>(ndc, 1.0, 1.0);
        let direction = near.xyz / near.w - frame.camera.xyz;
        let before = frame.previous_view_proj * vec4<f32>(direction, 0.0);
        movement = uv - (before.xy / before.w * vec2<f32>(0.5, -0.5) + 0.5);
    }
    let from_uv = uv - movement;
    // The first frame has no history.
    if frame.counts.z == 0u || any(from_uv < vec2<f32>(0.0)) || any(from_uv > vec2<f32>(1.0)) {
        return vec4<f32>(now, 1.0);
    }

    // History that does not fit the neighbourhood shows something that is no longer there.
    let old = to_ycocg(compress(sample_history(from_uv, size)));
    let reach = deviation * 1.25 + 1.0e-4;
    let offset = (old - mean) / reach;
    let excess = max(abs(offset.x), max(abs(offset.y), abs(offset.z)));
    let kept = from_ycocg(mean + (old - mean) / max(excess, 1.0));
    // The first frames average evenly, which converges fastest.
    let weight = max(1.0 / f32(frame.counts.z + 1u), 0.07);
    let blended = mix(max(kept, vec3<f32>(0.0)), compress(now), weight);
    return vec4<f32>(expand(blended), 1.0);
}
