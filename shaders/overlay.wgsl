//!include common.wgsl
// Edit mode: wireframe, vertex dots and tinted faces of one mesh, drawn over the
// finished image, so the colours below are what the display shows.

struct Overlay {
    // Rows of the affine model matrix.
    model: array<vec4<f32>, 3>,
    // x: 1 to draw through other surfaces, y: pixels per interface point
    options: vec4<f32>,
}

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var<uniform> overlay: Overlay;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    // Position inside a line or dot in pixels, and half of its size. Faces have size 0.
    @location(1) offset: vec2<f32>,
    @location(2) @interpolate(flat) half_width: f32,
    // From 0 to 1, how much a bone moves the surface. Only for faces that show weights.
    @location(3) weight: f32,
}

// Colours by style; the indices are in crates/aether_render/src/overlay.rs.
const COLORS = array<vec4<f32>, 7>(
    vec4<f32>(0.03, 0.03, 0.04, 0.8),  // edge
    vec4<f32>(1.0, 0.6, 0.2, 1.0),     // selected edge
    vec4<f32>(0.9, 0.15, 0.12, 1.0),   // seam
    vec4<f32>(0.3, 0.75, 0.95, 1.0),   // sharp edge
    vec4<f32>(0.02, 0.02, 0.03, 1.0),  // vertex
    vec4<f32>(1.0, 0.65, 0.25, 1.0),   // selected vertex
    vec4<f32>(1.0, 0.55, 0.15, 0.35),  // selected face
);
const WIDTHS = array<f32, 6>(1.0, 2.2, 2.4, 1.8, 5.0, 6.5);

fn to_clip(position: vec3<f32>) -> vec4<f32> {
    let p = vec4<f32>(position, 1.0);
    let world = vec3<f32>(
        dot(overlay.model[0], p),
        dot(overlay.model[1], p),
        dot(overlay.model[2], p),
    );
    return frame.steady_view_proj * vec4<f32>(world, 1.0);
}

// Moves towards the camera by a share of the distance, or of the height of orthographic views, so
// marks win over their own surface.
// Depth is reversed: larger is nearer.
fn biased(clip: vec4<f32>, bias: f32) -> vec4<f32> {
    let end = frame.projection.x * clip.w;
    var nearer = (clip.z - end) * (1.0 + bias) + end;
    if is_flat(frame) {
        nearer = clip.z + bias * 2.0 / (frame.viewport.w * frame.projection.y);
    }
    let depth = mix(nearer, clip.w * 0.9 + clip.z * 0.1, overlay.options.x);
    return vec4<f32>(clip.xy, min(depth, clip.w), clip.w);
}

fn output(clip: vec4<f32>, style: u32, offset: vec2<f32>, half_width: f32) -> VertexOutput {
    var colors = COLORS;
    return VertexOutput(clip, colors[style], offset, half_width, 0.0);
}

fn quad_corner(index: u32) -> vec2<f32> {
    // Two triangles from six vertices.
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(-1.0, 1.0),
        vec2<f32>(-1.0, 1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
    );
    return corners[index];
}

@vertex
fn edge(
    @builtin(vertex_index) index: u32,
    @location(0) start: vec3<f32>,
    @location(1) style: u32,
    @location(2) end: vec3<f32>,
) -> VertexOutput {
    var a = to_clip(start);
    var b = to_clip(end);
    // Cut off the part behind the camera, which has no place on the screen.
    let near = 1.0e-3;
    if a.w < near && b.w < near {
        return VertexOutput(vec4<f32>(2.0, 2.0, 2.0, 1.0), vec4<f32>(0.0), vec2<f32>(0.0), 0.0, 0.0);
    }
    if a.w < near {
        a = mix(a, b, (near - a.w) / (b.w - a.w));
    } else if b.w < near {
        b = mix(b, a, (near - b.w) / (a.w - b.w));
    }
    let corner = quad_corner(index);
    let half_size = frame.viewport.xy * 0.5;
    let line = (b.xy / b.w - a.xy / a.w) * half_size;
    let length_squared = dot(line, line);
    let along = select(vec2<f32>(1.0, 0.0), line * inverseSqrt(length_squared), length_squared > 1.0e-8);
    var widths = WIDTHS;
    let half_width = widths[style] * 0.5 * overlay.options.y;
    // One more pixel leaves room for a soft edge.
    let across = corner.y * (half_width + 1.0);
    let side = vec2<f32>(-along.y, along.x) * across;
    var clip = select(a, b, corner.x > 0.0);
    clip = vec4<f32>(clip.xy + side / half_size * clip.w, clip.zw);
    return output(biased(clip, 0.002), style, vec2<f32>(across, 0.0), half_width);
}

@vertex
fn dot_vertex(
    @builtin(vertex_index) index: u32,
    @location(0) position: vec3<f32>,
    @location(1) style: u32,
) -> VertexOutput {
    let corner = quad_corner(index);
    var clip = to_clip(position);
    var widths = WIDTHS;
    let half_width = widths[style] * 0.5 * overlay.options.y;
    let offset = corner * (half_width + 1.0);
    clip = vec4<f32>(clip.xy + offset * 2.0 / frame.viewport.xy * clip.w, clip.zw);
    return output(biased(clip, 0.003), style, offset, half_width);
}

@vertex
fn face(@location(0) position: vec3<f32>) -> VertexOutput {
    return output(biased(to_clip(position), 0.001), 6u, vec2<f32>(0.0), 0.0);
}

// Faces coloured by weight are told apart by a size below zero.
@vertex
fn weight_vertex(
    @location(0) position: vec3<f32>,
    @location(1) weight: f32,
) -> VertexOutput {
    let clip = biased(to_clip(position), 0.001);
    return VertexOutput(clip, vec4<f32>(0.0), vec2<f32>(0.0), -1.0, weight);
}

// From blue over green and yellow to red.
fn weight_color(weight: f32) -> vec3<f32> {
    let w = saturate(weight) * 4.0;
    return saturate(vec3<f32>(w - 2.0, 2.0 - abs(w - 2.0), 2.0 - w));
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    if in.half_width < 0.0 {
        return vec4<f32>(weight_color(in.weight), 0.7);
    }
    if in.half_width == 0.0 {
        return in.color;
    }
    let coverage = saturate(in.half_width + 0.5 - length(in.offset));
    return vec4<f32>(in.color.rgb, in.color.a * coverage);
}
