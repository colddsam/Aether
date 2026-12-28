//!include common.wgsl
//!include random.wgsl
// Volumetric fog in a grid of cells that follows the view ("froxels"). First the light that
// each cell scatters towards the camera is computed and smoothed over time, then it is added up
// from near to far.

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<storage, read> lights: array<PointLight>;
@group(0) @binding(2) var<storage, read> clusters: array<Cluster>;
//!include shadow_sampling.wgsl

// Scattered light and extinction, per metre.
@group(1) @binding(0) var old_cells: texture_3d<f32>;
@group(1) @binding(1) var linear_clamp: sampler;
@group(1) @binding(2) var out_cells: texture_storage_3d<rgba16float, write>;

const NEAREST = 0.2;

// Cells get deeper with the distance.
fn cell_depth(slice: f32, slices: f32) -> f32 {
    return NEAREST * pow(frame.fog_shape.w / NEAREST, slice / slices);
}

fn depth_slice(depth: f32) -> f32 {
    return log(max(depth, NEAREST) / NEAREST) / log(frame.fog_shape.w / NEAREST);
}

fn density_at(world: vec3<f32>) -> f32 {
    let above = max(world.y - frame.fog_shape.z, 0.0);
    return frame.fog_shape.x * exp(-above * frame.fog_shape.y);
}

// Henyey-Greenstein: how much light continues at an angle to where it came from.
fn phase(cosine: f32) -> f32 {
    let g = frame.fog_color.w;
    let k = 1.0 + g * g - 2.0 * g * cosine;
    return (1.0 - g * g) / (4.0 * PI * k * sqrt(k));
}

fn cell_ray(uv: vec2<f32>) -> vec3<f32> {
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let place = ndc / frame.viewport.zw;
    let right = vec3<f32>(frame.view[0].x, frame.view[1].x, frame.view[2].x);
    let up = vec3<f32>(frame.view[0].y, frame.view[1].y, frame.view[2].y);
    let back = vec3<f32>(frame.view[0].z, frame.view[1].z, frame.view[2].z);
    return right * place.x + up * place.y - back;
}

@compute @workgroup_size(4, 4, 4)
fn scatter(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(out_cells);
    if any(id >= size) {
        return;
    }
    seed_random(id.xy + id.z * vec2<u32>(37u, 17u), frame.counts.z, 7u);
    // A different place in the cell each frame.
    var shift = vec3<f32>(random(), random(), random());
    if frame.counts.z == 0u {
        shift = vec3<f32>(0.5);
    }
    let cells = vec3<f32>(size);
    let uv = (vec2<f32>(id.xy) + shift.xy) / cells.xy;
    let depth = cell_depth(f32(id.z) + shift.z, cells.z);
    let world = frame.camera.xyz + cell_ray(uv) * depth;
    let outward = normalize(world - frame.camera.xyz);

    var light = vec3<f32>(0.0);
    if any(frame.sun_color.rgb > vec3<f32>(0.0)) {
        let visible = sun_visibility(world, vec3<f32>(0.0));
        light += frame.sun_color.rgb * (visible * phase(dot(outward, frame.sun_direction.xyz)));
    }
    let tile = vec2<f32>(uv.x, 1.0 - uv.y);
    let x = min(u32(tile.x * f32(CLUSTERS_X)), CLUSTERS_X - 1u);
    let y = min(u32(tile.y * f32(CLUSTERS_Y)), CLUSTERS_Y - 1u);
    let near = frame.camera.w;
    let steps = log(max(depth, near) / near) / log(CLUSTER_FAR / near) * f32(CLUSTERS_Z);
    let z = min(u32(steps), CLUSTERS_Z - 1u);
    let cluster = x + CLUSTERS_X * (y + CLUSTERS_Y * z);
    let count = clusters[cluster].count;
    for (var i = 0u; i < count; i++) {
        let lamp = lights[clusters[cluster].lights[i]];
        let offset = lamp.position_range.xyz - world;
        // Close to a lamp, a cell sees the average over its own size.
        let squared = max(dot(offset, offset), 0.01 + 0.0004 * depth * depth);
        let ratio = squared / (lamp.position_range.w * lamp.position_range.w);
        let window = saturate(1.0 - ratio * ratio);
        let strength = window * window / squared;
        light += lamp.color.rgb * (strength * phase(dot(outward, normalize(offset))));
    }
    // The sky from all around.
    let sky = (sky_color(frame, vec3<f32>(0.0, 1.0, 0.0), 1.0)
        + sky_color(frame, vec3<f32>(0.0, -1.0, 0.0), 1.0)) * 0.5;
    light += sky * frame.sun_direction.w;

    let extinction = density_at(world);
    var cell = vec4<f32>(light * frame.fog_color.rgb * extinction, extinction);

    // The same place in the last frame, from the middle of the cell so that results settle.
    if frame.counts.z > 0u {
        let middle_uv = (vec2<f32>(id.xy) + 0.5) / cells.xy;
        let middle = cell_depth(f32(id.z) + 0.5, cells.z);
        let at = frame.camera.xyz + cell_ray(middle_uv) * middle;
        let clip = frame.previous_view_proj * vec4<f32>(at, 1.0);
        let old = vec3<f32>(clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5, depth_slice(clip.w));
        if clip.w > NEAREST && all(old > vec3<f32>(0.0)) && all(old < vec3<f32>(1.0)) {
            let weight = max(1.0 / f32(frame.counts.z + 1u), 0.05);
            cell = mix(textureSampleLevel(old_cells, linear_clamp, old, 0.0), cell, weight);
        }
    }
    textureStore(out_cells, id, cell);
}

// Adds up the cells along each ray: light in rgb, and the share that comes through in a.
@compute @workgroup_size(8, 8)
fn march(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(out_cells);
    if any(id.xy >= size.xy) {
        return;
    }
    let cells = vec3<f32>(size);
    let stretch = length(cell_ray((vec2<f32>(id.xy) + 0.5) / cells.xy));
    var light = vec3<f32>(0.0);
    var through = 1.0;
    var from_depth = 0.0;
    for (var z = 0u; z < size.z; z++) {
        let to_depth = cell_depth(f32(z) + 1.0, cells.z);
        let cell = textureLoad(old_cells, vec3<u32>(id.xy, z), 0);
        let passed = exp(-cell.a * (to_depth - from_depth) * stretch);
        // Exact for a cell of even density.
        let gathered = cell.rgb * select(0.0, (1.0 - passed) / max(cell.a, 1.0e-6), cell.a > 0.0);
        light += through * gathered;
        through *= passed;
        textureStore(out_cells, vec3<u32>(id.xy, z), vec4<f32>(light, through));
        from_depth = to_depth;
    }
}
