//!include common.wgsl
// Edit mode: wireframe, vertex dots and tinted faces of one mesh, drawn over the scene.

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
    // Position inside a dot, from -1 to 1.
    @location(1) corner: vec2<f32>,
}

// Display colours by style; the indices are in crates/aether_render/src/overlay.rs.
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

// The scene colour that exposure and tone mapping in composite.wgsl turn into `display`.
fn scene_color(display: vec3<f32>) -> vec3<f32> {
    let c = display;
    let linear = select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
    // The curve is a plain offset below this brightness.
    let color = min(linear, vec3<f32>(0.75));
    let low = min(color.r, min(color.g, color.b));
    let offset = select(0.04, sqrt(low / 6.25) - low, low < 0.04);
    return (color + offset) / max(frame.sun_color.w, 1.0e-6);
}

fn to_clip(position: vec3<f32>) -> vec4<f32> {
    let p = vec4<f32>(position, 1.0);
    let world = vec3<f32>(
        dot(overlay.model[0], p),
        dot(overlay.model[1], p),
        dot(overlay.model[2], p),
    );
    return frame.view_proj * vec4<f32>(world, 1.0);
}

// Moves towards the camera by a share of the distance, so marks win over their own surface.
// Depth is reversed: larger is nearer.
fn biased(clip: vec4<f32>, bias: f32) -> vec4<f32> {
    let depth = mix(clip.z * (1.0 + bias), clip.w * 0.9 + clip.z * 0.1, overlay.options.x);
    return vec4<f32>(clip.xy, min(depth, clip.w), clip.w);
}

fn output(clip: vec4<f32>, style: u32, corner: vec2<f32>) -> VertexOutput {
    var colors = COLORS;
    let color = colors[style];
    return VertexOutput(clip, vec4<f32>(scene_color(color.rgb), color.a), corner);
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
        return VertexOutput(vec4<f32>(2.0, 2.0, 2.0, 1.0), vec4<f32>(0.0), vec2<f32>(0.0));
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
    let side = vec2<f32>(-along.y, along.x) * corner.y * widths[style] * 0.5 * overlay.options.y;
    var clip = select(a, b, corner.x > 0.0);
    clip = vec4<f32>(clip.xy + side / half_size * clip.w, clip.zw);
    return output(biased(clip, 0.002), style, vec2<f32>(0.0));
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
    let offset = corner * widths[style] * overlay.options.y / frame.viewport.xy;
    clip = vec4<f32>(clip.xy + offset * clip.w, clip.zw);
    return output(biased(clip, 0.003), style, corner);
}

@vertex
fn face(@location(0) position: vec3<f32>) -> VertexOutput {
    return output(biased(to_clip(position), 0.001), 6u, vec2<f32>(0.0));
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    if dot(in.corner, in.corner) > 1.0 {
        discard;
    }
    return in.color;
}
