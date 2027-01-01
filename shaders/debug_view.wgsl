//!include common.wgsl
//!include meshlet_common.wgsl
// Shows intermediate results of the renderer instead of the finished image.

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var visibility: texture_2d<u32>;
@group(1) @binding(1) var depth: texture_depth_2d;
@group(1) @binding(2) var normals: texture_2d<f32>;
@group(1) @binding(3) var hiz: texture_2d<f32>;
@group(1) @binding(4) var layers: texture_2d<f32>;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> FullscreenOutput {
    return fullscreen(index, 0.0);
}

const BACKGROUND = vec3<f32>(0.09, 0.1, 0.12);

// A distinct colour for any number.
fn id_color(id: u32) -> vec3<f32> {
    var h = id * 2654435769u;
    h = (h ^ (h >> 15u)) * 2246822519u;
    h = h ^ (h >> 13u);
    let c = vec3<f32>(vec3<u32>(h, h >> 8u, h >> 16u) & vec3<u32>(255u)) / 255.0;
    return 0.25 + 0.75 * c;
}

fn shape_shade(pixel: vec2<i32>) -> f32 {
    let normal = decode_normal(textureLoad(normals, pixel, 0).xy);
    return 0.55 + 0.45 * saturate(dot(normal, normalize(vec3<f32>(0.4, 0.8, 0.45))));
}

@fragment
fn meshlet_view(in: FullscreenOutput) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(in.position.xy);
    let id = textureLoad(visibility, pixel, 0).xy;
    if id.x == 0u {
        // Meshes that are drawn without meshlets, as while they are being edited, stay grey.
        let empty = textureLoad(depth, pixel, 0) <= 0.0;
        return vec4<f32>(select(vec3<f32>(0.5) * shape_shade(pixel), BACKGROUND, empty), 1.0);
    }
    return vec4<f32>(id_color((id.y >> TRIANGLE_BITS) ^ (id.x << 20u)) * shape_shade(pixel), 1.0);
}

@fragment
fn triangle_view(in: FullscreenOutput) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(in.position.xy);
    let id = textureLoad(visibility, pixel, 0).xy;
    if id.x == 0u {
        let empty = textureLoad(depth, pixel, 0) <= 0.0;
        return vec4<f32>(select(vec3<f32>(0.5) * shape_shade(pixel), BACKGROUND, empty), 1.0);
    }
    return vec4<f32>(id_color(id.y ^ (id.x << 20u)) * shape_shade(pixel), 1.0);
}

@fragment
fn normal_view(in: FullscreenOutput) -> @location(0) vec4<f32> {
    let stored = textureLoad(normals, vec2<i32>(in.position.xy), 0);
    let normal = decode_normal(stored.xy);
    let empty = stored.w == 0.0;
    return vec4<f32>(select(normal * 0.5 + 0.5, BACKGROUND, empty), 1.0);
}

// Near is bright. Coarse texels show how the pyramid gathers the farthest depth.
@fragment
fn hiz_view(in: FullscreenOutput) -> @location(0) vec4<f32> {
    let level = min(3u, textureNumLevels(hiz) - 1u);
    let size = vec2<f32>(textureDimensions(hiz, level));
    let value = textureLoad(hiz, vec2<i32>(in.position.xy / frame.viewport.xy * size), level).r;
    if value <= 0.0 {
        return vec4<f32>(BACKGROUND, 1.0);
    }
    // A logarithmic scale of the distance.
    let nearness = frame.jitter.z / max(view_distance(frame, value), 1.0e-6);
    let steps = log2(max(nearness, 1.0e-8) / 0.0001);
    return vec4<f32>(vec3<f32>(saturate(steps / 12.0)) * vec3<f32>(0.75, 0.9, 1.0), 1.0);
}

// From blue for one layer over green and yellow to red for ten or more.
@fragment
fn overdraw_view(in: FullscreenOutput) -> @location(0) vec4<f32> {
    let count = textureLoad(layers, vec2<i32>(in.position.xy), 0).r;
    if count < 0.5 {
        return vec4<f32>(BACKGROUND, 1.0);
    }
    let t = saturate((count - 1.0) / 9.0) * 3.0;
    let cold = mix(vec3<f32>(0.1, 0.25, 0.8), vec3<f32>(0.1, 0.7, 0.35), saturate(t));
    let warm = mix(cold, vec3<f32>(0.95, 0.85, 0.2), saturate(t - 1.0));
    return vec4<f32>(mix(warm, vec3<f32>(0.9, 0.12, 0.1), saturate(t - 2.0)), 1.0);
}
