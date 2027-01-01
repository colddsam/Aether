//!include common.wgsl
// Infinite ground grid at y = 0 with 1 m and 10 m lines and coloured X and Z axes.

@group(0) @binding(0) var<uniform> frame: Frame;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> FullscreenOutput {
    return fullscreen(index, 0.5);
}

struct FragmentOutput {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
}

// Anti-aliased line coverage; fades out before the lines become too dense to resolve.
fn grid_lines(position: vec2<f32>, spacing: f32, width: vec2<f32>) -> f32 {
    let cell = position / spacing;
    let pixel = width / spacing;
    let distance = abs(fract(cell - 0.5) - 0.5) / max(pixel, vec2<f32>(1.0e-6));
    let coverage = (1.0 - min(distance, vec2<f32>(1.0))) * saturate(1.0 - pixel * 3.0);
    return max(coverage.x, coverage.y);
}

@fragment
fn fragment(in: FullscreenOutput) -> FragmentOutput {
    let near = frame.inv_view_proj * vec4<f32>(in.ndc, 1.0, 1.0);
    var origin = frame.camera.xyz;
    var direction = near.xyz / near.w - origin;
    if is_flat(frame) {
        origin = near.xyz / near.w;
        direction = -viewer_back(frame);
    }
    let t = -origin.y / direction.y;
    let hit = origin + direction * t;
    // Derivatives must be taken before any pixel is discarded.
    let width = max(fwidth(hit.xz), vec2<f32>(1.0e-5));
    if !(t > 0.0) {
        discard;
    }

    let minor = grid_lines(hit.xz, 1.0, width) * 0.22;
    let major = grid_lines(hit.xz, 10.0, width) * 0.42;
    var color = vec3<f32>(0.42);
    var alpha = max(minor, major);
    let axis = saturate(1.5 - abs(hit.xz) / width);
    if axis.y > 0.0 {
        color = mix(color, vec3<f32>(0.85, 0.09, 0.13), axis.y);
        alpha = max(alpha, axis.y * 0.9);
    }
    if axis.x > 0.0 {
        color = mix(color, vec3<f32>(0.08, 0.26, 0.9), axis.x);
        alpha = max(alpha, axis.x * 0.9);
    }
    // Fade towards the horizon, farther out when the camera is higher.
    let reach = 60.0 + abs(origin.y) * 12.0;
    alpha *= exp(-distance(hit, origin) / reach);

    let clip = frame.view_proj * vec4<f32>(hit, 1.0);
    var out: FragmentOutput;
    out.color = vec4<f32>(color, alpha);
    // Slightly farther than the plane, so surfaces lying on the ground win cleanly.
    let depth = clip.z / clip.w;
    if is_flat(frame) {
        // A thousandth of the height of the view.
        out.depth = depth - 0.002 / (frame.viewport.w * frame.projection.y);
    } else {
        out.depth = (depth - frame.projection.x) * 0.9995 + frame.projection.x;
    }
    return out;
}
