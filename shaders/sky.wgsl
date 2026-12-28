//!include common.wgsl
// Procedural gradient sky with a sun disc, drawn behind everything.

@group(0) @binding(0) var<uniform> frame: Frame;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> FullscreenOutput {
    // Reverse-Z: depth 0 is infinitely far away.
    return fullscreen(index, 0.0);
}

@fragment
fn fragment(in: FullscreenOutput) -> @location(0) vec4<f32> {
    let near = frame.inv_view_proj * vec4<f32>(in.ndc, 1.0, 1.0);
    let direction = normalize(near.xyz / near.w - frame.camera.xyz);
    var color = sky_color(frame, direction, 0.0);
    let alignment = saturate(dot(direction, frame.sun_direction.xyz));
    let above_horizon = smoothstep(-0.02, 0.02, direction.y);
    let disc = smoothstep(0.99985, 0.99992, alignment) * 12.0;
    let glow = pow(alignment, 900.0) * 0.5 + pow(alignment, 24.0) * 0.04;
    color += frame.sun_color.rgb * (disc + glow) * above_horizon;
    return vec4<f32>(color, 1.0);
}
