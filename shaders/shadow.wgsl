// Depth of the scene as seen from the sun, for one shadow cascade.

@group(0) @binding(0) var<uniform> view_proj: mat4x4<f32>;

@vertex
fn vertex(
    @location(0) position: vec3<f32>,
    @location(2) model_0: vec4<f32>,
    @location(3) model_1: vec4<f32>,
    @location(4) model_2: vec4<f32>,
) -> @builtin(position) vec4<f32> {
    let p = vec4<f32>(position, 1.0);
    let world = vec3<f32>(dot(model_0, p), dot(model_1, p), dot(model_2, p));
    return view_proj * vec4<f32>(world, 1.0);
}
