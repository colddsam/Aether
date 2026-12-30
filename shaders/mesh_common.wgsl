//!include common.wgsl
// Draws opaque meshes.
// The including shader provides `fn material(in: MaterialInput) -> MaterialValues`.

//!include lighting.wgsl

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) model_0: vec4<f32>,
    @location(3) model_1: vec4<f32>,
    @location(4) model_2: vec4<f32>,
    @location(5) base_color_metallic: vec4<f32>,
    @location(6) emissive_roughness: vec4<f32>,
    @location(7) uv: vec2<f32>,
    // The model matrix in the previous frame.
    @location(8) previous_0: vec4<f32>,
    @location(9) previous_1: vec4<f32>,
    @location(10) previous_2: vec4<f32>,
    // Bones and soft bodies also move the vertices themselves.
    @location(11) previous_position: vec3<f32>,
}

struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) @interpolate(flat) base_color_metallic: vec4<f32>,
    @location(3) @interpolate(flat) emissive_roughness: vec4<f32>,
    @location(4) object: vec3<f32>,
    @location(5) uv: vec2<f32>,
    // Clip-space x, y and w in this frame and the previous one.
    @location(6) now: vec3<f32>,
    @location(7) before: vec3<f32>,
}

@vertex
fn vertex(in: VertexInput) -> VertexOutput {
    // Rows of the affine model matrix.
    let position = vec4<f32>(in.position, 1.0);
    let world = vec3<f32>(
        dot(in.model_0, position),
        dot(in.model_1, position),
        dot(in.model_2, position),
    );
    // The cofactor matrix transforms normals correctly under non-uniform scale.
    let r0 = in.model_0.xyz;
    let r1 = in.model_1.xyz;
    let r2 = in.model_2.xyz;
    let normal = vec3<f32>(
        dot(cross(r1, r2), in.normal),
        dot(cross(r2, r0), in.normal),
        dot(cross(r0, r1), in.normal),
    );
    var out: VertexOutput;
    out.clip = frame.view_proj * vec4<f32>(world, 1.0);
    out.world = world;
    out.normal = normal;
    out.base_color_metallic = in.base_color_metallic;
    out.emissive_roughness = in.emissive_roughness;
    out.object = in.position;
    out.uv = in.uv;
    out.now = (frame.steady_view_proj * vec4<f32>(world, 1.0)).xyw;
    let old_position = vec4<f32>(in.previous_position, 1.0);
    let old_world = vec3<f32>(
        dot(in.previous_0, old_position),
        dot(in.previous_1, old_position),
        dot(in.previous_2, old_position),
    );
    out.before = (frame.previous_view_proj * vec4<f32>(old_world, 1.0)).xyw;
    return out;
}

// Position without the sub-pixel offset, for what is drawn after anti-aliasing.
@vertex
fn steady(
    @location(0) position: vec3<f32>,
    @location(2) model_0: vec4<f32>,
    @location(3) model_1: vec4<f32>,
    @location(4) model_2: vec4<f32>,
) -> @builtin(position) vec4<f32> {
    let p = vec4<f32>(position, 1.0);
    let world = vec3<f32>(dot(model_0, p), dot(model_1, p), dot(model_2, p));
    return frame.steady_view_proj * vec4<f32>(world, 1.0);
}

@fragment
fn fragment(in: VertexOutput) -> SceneOutput {
    let view = normalize(frame.camera.xyz - in.world);
    let world_dx = dpdx(in.world);
    let world_dy = dpdy(in.world);
    // The geometric normal, turned towards the viewer, lights back faces and mirrored
    // (negatively scaled) meshes correctly.
    var face = cross(world_dx, world_dy);
    face = select(-face, face, dot(face, view) >= 0.0);
    var normal = normalize(in.normal);
    normal = select(-normal, normal, dot(normal, face) >= 0.0);

    var input: MaterialInput;
    input.uv = in.uv;
    input.object = in.object;
    input.world = in.world;
    input.normal = normal;
    input.view = view;
    input.uv_dx = dpdx(in.uv);
    input.uv_dy = dpdy(in.uv);
    input.world_dx = world_dx;
    input.world_dy = world_dy;
    input.base_color_metallic = in.base_color_metallic;
    input.emissive_roughness = in.emissive_roughness;
    let values = material(input);
    let motion = (in.now.xy / in.now.z - in.before.xy / in.before.z) * vec2<f32>(0.5, -0.5);
    return light_surface(values, in.world, normal, view, in.clip.xy, motion);
}

// Silhouette mask for the selection outline.
@fragment
fn mask() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0);
}
