//!include common.wgsl
// Draws meshes: opaque ones, cut-out ones with their shadows, and those that light passes through.
// The including shader provides `fn material(in: MaterialInput) -> MaterialValues`.

//!include lighting.wgsl

// What a light sees, for the shadows of cut-out surfaces.
@group(2) @binding(0) var<uniform> light_view_proj: mat4x4<f32>;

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
    // Only hold something if the instance says so.
    @location(12) uv_2: vec2<f32>,
    @location(13) color: vec4<f32>,
    // See `Instance` in meshlet_common.wgsl.
    @location(14) more: vec4<u32>,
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
    @location(8) uv_2: vec2<f32>,
    @location(9) color: vec4<f32>,
    @location(10) @interpolate(flat) more: vec4<u32>,
}

fn place(in: VertexInput) -> VertexOutput {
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
    let has_more = in.more.x != 0u;
    out.uv_2 = select(vec2<f32>(0.0), in.uv_2, has_more);
    out.color = select(vec4<f32>(1.0), in.color, has_more);
    out.more = in.more;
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

@vertex
fn vertex(in: VertexInput) -> VertexOutput {
    return place(in);
}

@vertex
fn vertex_from_light(in: VertexInput) -> VertexOutput {
    var out = place(in);
    out.clip = light_view_proj * vec4<f32>(out.world, 1.0);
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

fn material_input(in: VertexOutput) -> MaterialInput {
    let view = towards_viewer(frame, in.world);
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
    input.uv_2 = in.uv_2;
    input.uv_2_dx = dpdx(in.uv_2);
    input.uv_2_dy = dpdy(in.uv_2);
    input.color = in.color;
    input.color_dx = dpdx(in.color);
    input.color_dy = dpdy(in.color);
    input.opacity = bitcast<f32>(in.more.z);
    input.flags = in.more.y;
    return input;
}

fn lit(in: VertexOutput, input: MaterialInput, values: MaterialValues, is_final: bool) -> SceneOutput {
    let motion = (in.now.xy / in.now.z - in.before.xy / in.before.z) * vec2<f32>(0.5, -0.5);
    return light_surface(values, in.world, input.normal, input.view, in.clip.xy, motion, is_final);
}

@fragment
fn fragment(in: VertexOutput) -> SceneOutput {
    let input = material_input(in);
    return lit(in, input, material(input), false);
}

fn is_cut_away(in: VertexOutput, values: MaterialValues) -> bool {
    return values.opacity < bitcast<f32>(in.more.w);
}

@fragment
fn fragment_cut(in: VertexOutput) -> SceneOutput {
    let input = material_input(in);
    let values = material(input);
    if is_cut_away(in, values) {
        discard;
    }
    return lit(in, input, values, false);
}

@fragment
fn fragment_cut_shadow(in: VertexOutput) {
    if is_cut_away(in, material(material_input(in))) {
        discard;
    }
}

// Goes over what is behind it. Nothing later adds light to it.
@fragment
fn fragment_blended(in: VertexOutput) -> @location(0) vec4<f32> {
    let input = material_input(in);
    let values = material(input);
    let out = lit(in, input, values, true);
    return vec4<f32>(out.color.rgb, saturate(values.opacity));
}

// Silhouette mask for the selection outline.
@fragment
fn mask() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0);
}
