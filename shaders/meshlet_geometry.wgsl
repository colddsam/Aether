//!include meshlet_common.wgsl

// Pairs of an instance and one of its meshlets.
@group(2) @binding(0) var<storage, read> visible: array<vec2<u32>>;
@group(2) @binding(1) var<storage, read> instances: array<Instance>;
@group(2) @binding(2) var<storage, read> meshlets: array<Meshlet>;
// Position, normal and UV: 8 numbers each. Behind those of a mesh, the same room can hold a
// second UV and a colour for each.
@group(2) @binding(3) var<storage, read> vertex_data: array<f32>;
@group(2) @binding(4) var<storage, read> vertex_indices: array<u32>;
@group(2) @binding(5) var<storage, read> meshlet_triangles: array<u32>;

// Places in `vertex_data` of the corners of a triangle. `shift` is from `Instance::bent`.
fn triangle_vertices(meshlet: u32, triangle: u32, shift: u32) -> vec3<u32> {
    let corners = meshlet_triangles[meshlets[meshlet].triangle_offset + triangle];
    let first = meshlets[meshlet].vertex_offset;
    return 8u * (shift + vec3<u32>(
        vertex_indices[first + (corners & 0xffu)],
        vertex_indices[first + ((corners >> 8u) & 0xffu)],
        vertex_indices[first + ((corners >> 16u) & 0xffu)],
    ));
}

fn vertex_position(at: u32) -> vec3<f32> {
    return vec3<f32>(vertex_data[at], vertex_data[at + 1u], vertex_data[at + 2u]);
}

fn vertex_normal(at: u32) -> vec3<f32> {
    return vec3<f32>(vertex_data[at + 3u], vertex_data[at + 4u], vertex_data[at + 5u]);
}

fn more_uv(at: u32) -> vec2<f32> {
    return vec2<f32>(vertex_data[at], vertex_data[at + 1u]);
}

fn more_color(at: u32) -> vec4<f32> {
    return vec4<f32>(
        vertex_data[at + 2u],
        vertex_data[at + 3u],
        vertex_data[at + 4u],
        vertex_data[at + 5u],
    );
}

fn vertex_uv(at: u32) -> vec2<f32> {
    return vec2<f32>(vertex_data[at + 6u], vertex_data[at + 7u]);
}
