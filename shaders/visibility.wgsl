//!include common.wgsl
//!include meshlet_geometry.wgsl
// Draws the visible meshlets. Each pixel stores only which triangle covers it.

@group(0) @binding(0) var<uniform> frame: Frame;

struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
    // Instance plus one, and the meshlet and triangle.
    @location(0) @interpolate(flat) id: vec2<u32>,
}

@vertex
fn vertex(
    @builtin(vertex_index) index: u32,
    @builtin(instance_index) place: u32,
) -> VertexOutput {
    let which = visible[place];
    let triangle = index / 3u;
    var out: VertexOutput;
    if triangle >= meshlets[which.y].triangle_count {
        // Size classes are drawn with the most triangles of the class; the rest are points.
        out.clip = vec4<f32>(0.0, 0.0, 0.0, 1.0);
        return out;
    }
    let corners = triangle_vertices(which.y, triangle, instances[which.x].bent.x);
    let position = vertex_position(corners[index % 3u]);
    let world = transform(instances[which.x].model, position);
    out.clip = frame.view_proj * vec4<f32>(world, 1.0);
    out.id = vec2<u32>(which.x + 1u, (which.y << TRIANGLE_BITS) | triangle);
    return out;
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec2<u32> {
    return in.id;
}

// Counts the triangles that cover each pixel.
@fragment
fn overdraw() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0);
}
