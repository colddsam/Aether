//!include common.wgsl
//!include lighting.wgsl
//!include meshlet_geometry.wgsl
// Shades the visibility buffer. The attributes of each pixel are computed from the triangle
// that covers it, and so is how they change towards the neighbouring pixels.
// The including shader provides `fn material(in: MaterialInput) -> MaterialValues`.

@group(3) @binding(0) var visibility: texture_2d<u32>;

// The instance index selects the material, see material_id.wgsl.
@vertex
fn vertex(
    @builtin(vertex_index) index: u32,
    @builtin(instance_index) material_index: u32,
) -> FullscreenOutput {
    return fullscreen(index, f32(material_index) / 65535.0);
}

// Where a ray from the camera meets the plane of a triangle, in barycentric coordinates.
fn intersect(corner: vec3<f32>, e1: vec3<f32>, e2: vec3<f32>, ray: vec3<f32>) -> vec3<f32> {
    let to_corner = frame.camera.xyz - corner;
    let p = cross(ray, e2);
    let volume = dot(e1, p);
    let scale = 1.0 / select(volume, 1.0e-30, abs(volume) < 1.0e-30);
    let u = dot(to_corner, p) * scale;
    let v = dot(ray, cross(to_corner, e1)) * scale;
    return vec3<f32>(1.0 - u - v, u, v);
}

fn screen_position(view_proj: mat4x4<f32>, world: vec3<f32>) -> vec2<f32> {
    let clip = view_proj * vec4<f32>(world, 1.0);
    return clip.xy / clip.w;
}

@fragment
fn fragment(in: FullscreenOutput) -> SceneOutput {
    let id = textureLoad(visibility, vec2<i32>(in.position.xy), 0).xy;
    if id.x == 0u {
        discard;
    }
    let rows = instances[id.x - 1u].model;
    let bent = instances[id.x - 1u].bent;
    let triangle = id.y & ((1u << TRIANGLE_BITS) - 1u);
    let corners = triangle_vertices(id.y >> TRIANGLE_BITS, triangle, bent.x);
    let p0 = vertex_position(corners.x);
    let p1 = vertex_position(corners.y);
    let p2 = vertex_position(corners.z);
    let w0 = transform(rows, p0);
    let e1 = transform_direction(rows, p1 - p0);
    let e2 = transform_direction(rows, p2 - p0);

    // Rays through this pixel, the one to the right and the one below.
    let right = vec3<f32>(frame.view[0].x, frame.view[1].x, frame.view[2].x);
    let up = vec3<f32>(frame.view[0].y, frame.view[1].y, frame.view[2].y);
    let back = vec3<f32>(frame.view[0].z, frame.view[1].z, frame.view[2].z);
    let place = (in.ndc - frame.jitter.xy) / frame.viewport.zw;
    let ray = right * place.x + up * place.y - back;
    let step = 2.0 / (frame.viewport.xy * frame.viewport.zw);
    let b = intersect(w0, e1, e2, ray);
    let bx = intersect(w0, e1, e2, ray + right * step.x);
    let by = intersect(w0, e1, e2, ray - up * step.y);

    let world = w0 + e1 * b.y + e2 * b.z;
    let view = normalize(frame.camera.xyz - world);
    var face = cross(e1, e2);
    face = select(-face, face, dot(face, view) >= 0.0);
    let n0 = vertex_normal(corners.x);
    let n1 = vertex_normal(corners.y);
    let n2 = vertex_normal(corners.z);
    var normal = normalize(transform_normal(rows, n0 * b.x + n1 * b.y + n2 * b.z));
    let side = select(-1.0, 1.0, dot(normal, face) >= 0.0);
    normal *= side;

    let t0 = vertex_uv(corners.x);
    let t1 = vertex_uv(corners.y);
    let t2 = vertex_uv(corners.z);
    let dx = bx - b;
    let dy = by - b;
    var input: MaterialInput;
    input.uv = t0 * b.x + t1 * b.y + t2 * b.z;
    input.object = p0 * b.x + p1 * b.y + p2 * b.z;
    input.world = world;
    input.normal = normal;
    input.view = view;
    input.uv_dx = t0 * dx.x + t1 * dx.y + t2 * dx.z;
    input.uv_dy = t0 * dy.x + t1 * dy.y + t2 * dy.z;
    input.object_dx = p0 * dx.x + p1 * dx.y + p2 * dx.z;
    input.object_dy = p0 * dy.x + p1 * dy.y + p2 * dy.z;
    input.world_dx = e1 * dx.y + e2 * dx.z;
    input.world_dy = e1 * dy.y + e2 * dy.z;
    let normal_x = transform_normal(rows, n0 * bx.x + n1 * bx.y + n2 * bx.z);
    let normal_y = transform_normal(rows, n0 * by.x + n1 * by.y + n2 * by.z);
    input.normal_dx = normalize(normal_x) * side - normal;
    input.normal_dy = normalize(normal_y) * side - normal;
    input.base_color_metallic = instances[id.x - 1u].base_color_metallic;
    input.emissive_roughness = instances[id.x - 1u].emissive_roughness;
    let values = material(input);

    // Bones and soft bodies also move the triangle itself.
    let old_corners = corners + 8u * (bent.y - bent.x);
    let old_object = vertex_position(old_corners.x) * b.x + vertex_position(old_corners.y) * b.y
        + vertex_position(old_corners.z) * b.z;
    let old_world = transform(instances[id.x - 1u].previous, old_object);
    let motion = (screen_position(frame.steady_view_proj, world)
        - screen_position(frame.previous_view_proj, old_world)) * vec2<f32>(0.5, -0.5);
    return light_surface(values, world, normal, view, in.position.xy, motion);
}
