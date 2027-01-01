//!include common.wgsl
// Forward+ light culling: lists the lamps that touch each view-space cluster.

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<storage, read> lights: array<Lamp>;
@group(0) @binding(2) var<storage, read_write> clusters: array<Cluster>;

fn slice_depth(slice: u32) -> f32 {
    let near = frame.camera.w;
    return near * pow(CLUSTER_FAR / near, f32(slice) / f32(CLUSTERS_Z));
}

@compute @workgroup_size(4, 3, 4)
fn cull(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id >= vec3<u32>(CLUSTERS_X, CLUSTERS_Y, CLUSTERS_Z)) {
        return;
    }
    // The first and last slices also cover everything nearer and farther.
    let near = select(slice_depth(id.z), 0.0, id.z == 0u);
    let far = select(slice_depth(id.z + 1u), 1.0e5, id.z == CLUSTERS_Z - 1u);

    let tiles = vec2<f32>(f32(CLUSTERS_X), f32(CLUSTERS_Y));
    let ndc_min = vec2<f32>(id.xy) / tiles * 2.0 - 1.0;
    let ndc_max = vec2<f32>(id.xy + 1u) / tiles * 2.0 - 1.0;
    // View-space x and y, per unit of depth unless the view is orthographic.
    let slope_min = ndc_min / frame.viewport.zw;
    let slope_max = ndc_max / frame.viewport.zw;
    let widths = select(vec2<f32>(near, far), vec2<f32>(1.0), is_flat(frame));
    let box_min = vec3<f32>(min(slope_min * widths.x, slope_min * widths.y), -far);
    let box_max = vec3<f32>(max(slope_max * widths.x, slope_max * widths.y), -near);

    let index = id.x + CLUSTERS_X * (id.y + CLUSTERS_Y * id.z);
    var count = 0u;
    for (var i = 0u; i < frame.counts.x && count < MAX_CLUSTER_LIGHTS; i++) {
        let light = lights[i].position_range;
        let center = (frame.view * vec4<f32>(light.xyz, 1.0)).xyz;
        let offset = center - clamp(center, box_min, box_max);
        if dot(offset, offset) <= light.w * light.w {
            clusters[index].lights[count] = i;
            count++;
        }
    }
    clusters[index].count = count;
}
