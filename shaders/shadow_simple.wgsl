// Like /shaders/shadow.wgsl, with the simplified triangles that rays use. Drawn where the
// difference is smaller than the shadow map can show.

@group(0) @binding(0) var<uniform> view_proj: mat4x4<f32>;

struct RayTriangle {
    corner: vec4<f32>,
    e1: vec4<f32>,
    e2: vec4<f32>,
}

@group(1) @binding(0) var<storage, read> triangles: array<RayTriangle>;

@vertex
fn vertex(
    @builtin(vertex_index) index: u32,
    @location(2) model_0: vec4<f32>,
    @location(3) model_1: vec4<f32>,
    @location(4) model_2: vec4<f32>,
) -> @builtin(position) vec4<f32> {
    let triangle = triangles[index / 3u];
    var position = triangle.corner.xyz;
    switch index % 3u {
        case 1u: { position += triangle.e1.xyz; }
        case 2u: { position += triangle.e2.xyz; }
        default: {}
    }
    let p = vec4<f32>(position, 1.0);
    let world = vec3<f32>(dot(model_0, p), dot(model_1, p), dot(model_2, p));
    return view_proj * vec4<f32>(world, 1.0);
}
