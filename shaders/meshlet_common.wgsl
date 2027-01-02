// Meshlets, their vertices, and the instances they belong to.
// The Rust mirrors are in crates/aether_render/src/meshlet and src/gpu_types.rs.

struct Meshlet {
    // Centre and radius.
    sphere: vec4<f32>,
    // Average normal, and the sine of the widest angle to it.
    cone: vec4<f32>,
    lod_sphere: vec4<f32>,
    parent_sphere: vec4<f32>,
    error: f32,
    parent_error: f32,
    vertex_offset: u32,
    triangle_offset: u32,
    vertex_count: u32,
    triangle_count: u32,
    level: u32,
    padding: u32,
}

struct Instance {
    // Rows of the affine model matrix.
    model: array<vec4<f32>, 3>,
    base_color_metallic: vec4<f32>,
    emissive_roughness: vec4<f32>,
    // `model` in the previous frame.
    previous: array<vec4<f32>, 3>,
    // x: where the second UVs and colours of the mesh are, counted from its vertices at rest, or
    // 0 without them, y: flags, z: opacity, w: where cut-out surfaces end
    more: vec4<u32>,
    // x: first meshlet, y: meshlets, z: meshlets of all instances before this one,
    // w: material and flags
    links: vec4<u32>,
    // How far the vertices of a bent mesh are from those at rest: x: now, y: in the previous
    // frame. Wraps around.
    bent: vec4<u32>,
}

const MATERIAL_MASK = 0xffffu;
// Triangles that face away are hidden by others.
const LINK_CLOSED = 0x10000u;

// Bits of a packed meshlet and triangle that hold the triangle.
const TRIANGLE_BITS = 7u;

fn transform(rows: array<vec4<f32>, 3>, point: vec3<f32>) -> vec3<f32> {
    let p = vec4<f32>(point, 1.0);
    return vec3<f32>(dot(rows[0], p), dot(rows[1], p), dot(rows[2], p));
}

fn transform_direction(rows: array<vec4<f32>, 3>, v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(rows[0].xyz, v), dot(rows[1].xyz, v), dot(rows[2].xyz, v));
}

// The cofactor matrix transforms normals correctly under non-uniform scale.
fn transform_normal(rows: array<vec4<f32>, 3>, n: vec3<f32>) -> vec3<f32> {
    let r0 = rows[0].xyz;
    let r1 = rows[1].xyz;
    let r2 = rows[2].xyz;
    return vec3<f32>(dot(cross(r1, r2), n), dot(cross(r2, r0), n), dot(cross(r0, r1), n));
}
